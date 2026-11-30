#!/usr/bin/env bash
# reading: producer=helm_release_revision_vs_workload_rev
# reading: series=helm_release_revision_vs_workload_rev=verdict
# reading: note=安装/升级/回滚面：helm release 停在哪一版、现网工作负载滚到哪一版、两者是否同一版。判词：helm_release_revision_vs_workload_rev（release 与工作负载不是同一版时，升级/回滚都没生效）
# 读「升级路径还能不能走」：helm release 停在哪一版、现网工作负载走到哪一版、两者差多久。
#
# 为什么需要这一格：工作负载每天靠主线 `set image` 滚动，helm release 可以一直停在
# 安装那天而没有任何读数会因此变红——2026-10-19 实测 release 是 revision 1（2026-09-23
# 安装），同一集群的 `deployment/cogneva` 已经 revision 546。投递探测
# （`detect_delivery`）看到既有 release 就选 helm upgrade，也就是说**用户视角的升级
# 路径**正是这条没人走的路；它的新鲜度在树里没有任何门、在现网没有任何序列。
#
# 这里只回答「最近一次真升级是什么时候、离现网差多少」，不执行任何升级/补标。
# 归属校验（34/69 个对象缺 `managed-by`）是另一件事，见 internal-docs
# `2026-10-19_安装升级回滚面_升级卡在归属校验.md`。
#
# `delivery` 这一格是 2026-10-21 补的：一条 `failed` 的 release 有两种完全不同的处境，
# 处置相反，而只看 release 那一侧它们同形——(a) release 就是这台集群的投递路径、那次
# upgrade 失败了 ⇒ 重跑或回滚；(b) 投递一直是 apply 链（工作负载跑 `main-<rev>` 签），
# release 只是上一次试 helm 留下的记录 ⇒ 删掉那条记录，`helm upgrade` 重跑多少次都只会
# 再撞一次字段所有权冲突。判据是镜像签而不是 `app.kubernetes.io/managed-by: Helm`：
# chart 自己把这个标签写进了渲染产物，apply 上去的对象同样带着它。
#
# 只读。每行一个 key=value。退出码：
#   0 release 已越过初始安装且 `status=deployed`，或这台集群根本不走 helm（无 release）
#   1 release 停在 revision 1 而工作负载已经滚过（升级路径从未执行过），
#     或 release 的 status 不是 deployed（failed/pending-* 都算——修订号前移不等于升级成功；
#     2026-10-19 实测 rev 2 failed 被只比修订号的旧判词读成了 current）
#   3 判不了（helm 不在、release 读不到、status 读不到、工作负载读不到——与「没有 release」不同）
#
# 用法：
#   bash scripts/host/cogneva-upgrade-path-reading.sh
#   bash scripts/host/cogneva-upgrade-path-reading.sh --prometheus   # 文本暴露格式
#   COGNEVA_HELM_LIST_JSON='[]' bash ...（测试注入）
#
# `--prometheus` 是给宿主读数通道用的（名册一行接一行地跑，
# 由 `cogneva-host-readings.sh` 并到 9464 端口）：面表第 10 列按 PromQL 查，而这几个
# 数是宿主侧才看得见的（helm 状态 Secret + 现网 Deployment），不进通道这一面永远 absent。
# 退出码与键值模式一致；**退 3 时一条序列都不印**（连 HELP 也不印），没量到与量到 0
# 必须不同形。序列：
#   helm_release_revision_vs_workload_rev{release_revision,workload_rev,status,state,delivery} 1 相等且 deployed
#   helm_release_revision{...} / workload_revision{...}  两个数各自一个 gauge
#
# **事实只由值承载**：判据只读值（`< 1` 即红），标签是给人看的描述，任何判据都不该从
# 标签反推结论。两种表达各自成立、哪天真分叉了没人发现，是哨兵坏掉的常见形状；所以
# 值不是与标签并列的第二个结论，而是同一段计算的结果——测试拿标签重算一遍值，要求相等
# （`ck_consistent`）。唯一被判据读取的标签是 `state`，而它不是事实，是**适用性开关**：
# `no-release` 说的是「这台集群不走 helm，这条判据不该在这里响」，apply 投递的集群
# 不排掉它会恒 hold。`status` 只做描述——`status="failed"` 与值 0 说的确实是同一件事，
# 但只有值是判据入口。
set -uo pipefail

# 参数只有两种形态。**通配分支是这一族的守卫本体，不是顺手写的防御**：宿主读数
# 生产者不许自带服务端口——每多开一个端口就是这台机器上最稀缺的东西，2026-10-20 已经
# 撞过一次（9465 同时被两个面点名）。聚合器对每一行都跑一次 `--serve`，要求按「用法
# 不对」退 2；少了这一支，`--serve` 会被当成「没给参数」，照常做一次读数并按漂移退 1，
# 那一格就永远红。`--key-value` 是不给参数时的同一个模式，写出来只是让用法可枚举。
MODE=""
case "${1:-}" in
    ''|--key-value) ;;
    --prometheus) MODE=--prometheus ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
esac

NS="${COGNEVA_NS:-cogneva}"
RELEASE="${COGNEVA_RELEASE:-cogneva}"
DEPLOY="${COGNEVA_DEPLOY:-cogneva}"
HELM="${COGNEVA_HELM:-}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"
# 本机用户读不了 ~/.kube/config（0600，属主是 root 侧写的），而 root 的集群
# admin kubeconfig 在 k3s 的固定路径上；sudo 之后的 helm 只有用这份才连得上
# （用 ~/.kube/config 会被当成空配置，退到 dial 127.0.0.1:8080）。
K3S_KUBECONFIG="${COGNEVA_K3S_KUBECONFIG:-/etc/rancher/k3s/k3s.yaml}"

helm_via=""
helm_err=""

# 依次尝试：环境里指定的 helm → 本机 helm → sudo + k3s admin kubeconfig。
# 三条都失败才算「读不到」；第一次成功即返回。
helm_list() {
    local errf rc
    errf="$(mktemp)" || return 1
    if [ -n "$HELM" ]; then
        if ! command -v "$HELM" >/dev/null 2>&1; then
            helm_err="helm-not-found"
            rm -f "$errf"
            return 127
        fi
        list_json="$("$HELM" -n "$NS" list -o json 2>"$errf")"; rc=$?
        helm_err="$(head -1 "$errf")"
        if [ "$rc" -eq 0 ]; then helm_via="$HELM"; fi
        rm -f "$errf"
        return "$rc"
    fi
    if command -v helm >/dev/null 2>&1; then
        list_json="$(helm -n "$NS" list -o json 2>"$errf")"; rc=$?
        helm_err="$(head -1 "$errf")"
        if [ "$rc" -eq 0 ]; then helm_via="helm"; rm -f "$errf"; return 0; fi
    fi
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null \
        && [ -f "$K3S_KUBECONFIG" ]; then
        list_json="$(sudo -n env KUBECONFIG="$K3S_KUBECONFIG" \
            helm -n "$NS" list -o json 2>"$errf")"; rc=$?
        helm_err="$(head -1 "$errf")"
        if [ "$rc" -eq 0 ]; then helm_via="sudo+${K3S_KUBECONFIG}"; fi
        rm -f "$errf"
        return "$rc"
    fi
    rm -f "$errf"
    [ -n "$helm_err" ] || helm_err="no usable helm (local, sudo+k3s)"
    return 127
}

if [ -n "${COGNEVA_HELM_LIST_JSON+x}" ]; then
    list_json="$COGNEVA_HELM_LIST_JSON"
    helm_rc=0
else
    helm_list
    helm_rc=$?
fi

if [ "$helm_rc" -ne 0 ]; then
    [ "$MODE" = "--prometheus" ] && exit 3
    echo "verdict=unreadable"
    if [ "$helm_rc" -eq 127 ] && [ "$helm_err" = "helm-not-found" ]; then
        echo "reason=helm-not-found"
    else
        echo "reason=helm-list-failed"
    fi
    [ -n "$helm_err" ] && echo "helm_error=$helm_err"
    exit 3
fi

# 路由旁注只在键值模式印：暴露表里一行不合语法就整张解析不了。
[ -n "$helm_via" ] && [ "$MODE" != "--prometheus" ] && echo "helm_via=$helm_via"

if [ -n "${COGNEVA_LIVE_DEPLOY_JSON+x}" ]; then
    live_json="$COGNEVA_LIVE_DEPLOY_JSON"
else
    live_json="$($KUBECTL -n "$NS" get deploy "$DEPLOY" -o json 2>/dev/null)"
fi

if [ -z "$live_json" ]; then
    echo "verdict=unreadable"
    echo "reason=workload-unreadable"
    exit 3
fi

out="$(
    python3 - "$RELEASE" "$list_json" "$live_json" <<'PYEOF'
import json, re, sys
from datetime import datetime, timezone

release, list_raw, live_raw = sys.argv[1:4]

def emit(k, v):
    print("%s=%s" % (k, v))

def find_release(raw, name):
    try:
        items = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(items, list):
        return None
    for it in items:
        if isinstance(it, dict) and it.get("name") == name:
            return it
    return None

rel = find_release(list_raw, release)
if rel is None:
    emit("release", "none")
    # 面表那一格在这里没有比较可言：这台上没有 release。印一个说得出理由的值，
    # 而不是让读者去两行里找不到分子、或者把它读成 0。
    emit("helm_release_revision_vs_workload_rev", "no-release")
    emit("verdict", "no-release")
    sys.exit(0)

rev = rel.get("revision")
updated = rel.get("updated") or ""
emit("release", rel.get("name", release))
emit("release_revision", rev if rev is not None else "")
emit("release_status", rel.get("status", ""))
emit("release_chart", rel.get("chart", ""))
emit("release_app", rel.get("app_version", ""))
emit("release_updated", updated)

age = ""
if len(updated) >= 19:
    try:
        # helm prints `updated` in local time with a numeric offset, e.g.
        # "2026-10-19 18:06:13.536236263 +0800 CST". Slicing the first 19
        # characters and calling it UTC drops that offset, so a +0800 host
        # reads a release updated eight hours in the future as a negative age
        # (2026-10-19 实测 release_age_days=-0.3). Parse the offset when it is
        # there; keep the old path for strings that carry none.
        m = re.match(r"(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})(?:\.\d+)? ([+-]\d{4})", updated)
        if m:
            when = datetime.strptime(m.group(1) + " " + m.group(2), "%Y-%m-%d %H:%M:%S %z")
        else:
            when = datetime.strptime(updated[:19], "%Y-%m-%d %H:%M:%S").replace(tzinfo=timezone.utc)
        age = "%.1f" % ((datetime.now(timezone.utc) - when).total_seconds() / 86400.0)
    except ValueError:
        age = ""
emit("release_age_days", age if age else "<unparsed>")

try:
    live = json.loads(live_raw)
except ValueError:
    live = None
if not isinstance(live, dict):
    emit("verdict", "unreadable")
    sys.exit(3)

meta = live.get("metadata") or {}
ann = meta.get("annotations") or {}
lbl = meta.get("labels") or {}
drev = ann.get("deployment.kubernetes.io/revision", "")
tainers = ((live.get("spec") or {}).get("template") or {}).get("spec", {}).get("containers") or []
image = tainers[0].get("image", "") if tainers else ""
tag = image.rsplit(":", 1)[-1] if ":" in image.rsplit("/", 1)[-1] else ""
live_rev = tag[len("main-"):] if tag.startswith("main-") else ""

emit("deploy_revision", drev)
emit("deploy_image", image)
emit("deploy_app_version", lbl.get("app.kubernetes.io/version", ""))
emit("live_image_rev", live_rev or "<not-a-main-tag>")
# 谁在写这个工作负载的 Pod 模板？答案只有一个可靠的凭据：`main-<rev>` 这个签只有主线
# 部署器会写，helm 渲染的是 values 里的 tag（`0.5.x` / `local`）。
#
# 不能用 `app.kubernetes.io/managed-by: Helm` 判：chart 自己把这个标签写进了渲染产物
# （`_helpers.tpl` 里是 `.Release.Service`，`helm template` 时它取 `Helm`），所以经
# apply 投递的对象一字不差地带着它。2026-10-21 本机实测：release 停在 revision 2 /
# failed，工作负载跑着 `main-a53c3bce5df6`，而那个标签仍在——按它判会把一台 apply
# 集群读成「helm 管的集群升级失败」，处置也就错成了「重跑 upgrade」（重跑必撞字段所有权，
# 见下）。
#
# 这一格要分开的是两件事，它们的处置相反：release 是投递路径而升级失败 ⇒ 重跑或回滚；
# release 只是上一次试 helm 留下的记录、投递一直是 apply 链 ⇒ 删掉那条记录，别碰 upgrade。
emit("release_delivery", "deployer" if live_rev else "helm")
# 面表把安装/升级/回滚面的一次读数命名为 `helm_release_revision_vs_workload_rev`。
# 那一次读数就是这两个修订号的比较，所以在这里用同一个名字印出来：读者 grep 得到它，
# 不必自己去两行里拼；没有 release 时分子为空，不冒充 0。
emit("helm_release_revision_vs_workload_rev",
     "%s/%s" % ("" if rev is None else rev, drev))

try:
    drev_i = int(drev)
except (TypeError, ValueError):
    drev_i = 0
try:
    rrev_i = int(rev)
except (TypeError, ValueError):
    rrev_i = 0

status = rel.get("status", "")
if not status:
    # 没有 status 就判不了能不能信修订号。空值不许落进 current。
    emit("verdict", "unreadable")
    sys.exit(3)
if status != "deployed":
    emit("verdict", "release-not-deployed")
    sys.exit(1)
if rrev_i <= 1 and drev_i > 1:
    emit("verdict", "never-upgraded")
    sys.exit(1)
emit("verdict", "current")
sys.exit(0)
PYEOF
)"
rc=$?
if [ "$MODE" = "--prometheus" ]; then
    # 读不到就一条序列都不印：只印 HELP 不看样本，会让「刚重启还没采到」与
    # 「生产者死了」在面板上同形。
    [ "$rc" -eq 3 ] && exit 3
    # `helm_via=` 这类旁注不是样本：整张暴露表里一行不合语法就整张解析不了。
    kv() { printf '%s\n' "$out" | sed -n "s/^$1=//p" | head -1; }
    numeric() { case "$1" in ''|*[!0-9]*) return 1 ;; *) return 0 ;; esac; }
    rel="$(kv helm_release_revision_vs_workload_rev)"
    release_rev="${rel%%/*}"
    workload_rev="${rel##*/}"
    status="$(kv release_status)"
    same=0
    # `no-release` 是「这台集群不走 helm」，不是失败：判据按 state 把它排掉，
    # 否则 apply 投递的集群会永远 hold（那条路的正确答案在 `no-release` 分支里）。
    state="release"
    if ! numeric "$release_rev"; then
        state="no-release"
    elif numeric "$workload_rev" && [ "$release_rev" = "$workload_rev" ] && [ "$status" = deployed ]; then
        same=1
    fi
    # `delivery` 说的是「这台集群的投递路径是谁」：`deployer` 表示工作负载跑着
    # `main-<rev>` 签、Pod 模板是主线部署器写的，那条 release 只是历史记录——它与
    # 同一条 release 真在管这台集群（`delivery="helm"`）处置相反，所以必须进标签，
    # 否则规则触发的告警把两种相反的动作说成同一句话。
    delivery="$(kv release_delivery)"
    [ -n "$delivery" ] || delivery="unknown"
    printf '# HELP helm_release_revision_vs_workload_rev Whether the helm release sits on the revision the workloads run, and is deployed.\n'
    printf '# TYPE helm_release_revision_vs_workload_rev gauge\n'
    printf 'helm_release_revision_vs_workload_rev{release_revision="%s",workload_rev="%s",status="%s",state="%s",delivery="%s"} %s\n' \
        "$release_rev" "$workload_rev" "$status" "$state" "$delivery" "$same"
    # 两个数各自一个 gauge；没 release（`no-release`）时不印样本，因为那不是数字。
    if numeric "$release_rev"; then
        printf '# HELP helm_release_revision The helm release revision the cluster reports.\n'
        printf '# TYPE helm_release_revision gauge\n'
        printf 'helm_release_revision{status="%s"} %s\n' "$status" "$release_rev"
    fi
    wrev="$(kv deploy_revision)"
    if numeric "$wrev"; then
        printf '# HELP workload_revision The deployment revision the workloads carry, independent of helm.\n'
        printf '# TYPE workload_revision gauge\n'
        printf 'workload_revision %s\n' "$wrev"
    fi
    exit "$rc"
fi
printf '%s\n' "$out"
exit "$rc"
