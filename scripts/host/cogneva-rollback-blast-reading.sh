#!/usr/bin/env bash
# reading: producer=helm_rollback_blast
# reading: series=helm_rollback_blast_asymmetry
# reading: note=安装/升级/回滚面：唯一那个回滚目标会删掉几个对象、换掉几处镜像（helm rollback 是三方合并不是倒带；脚本自印判词，退 0/1/3）
# 读「回滚会删掉什么、会把哪些镜像换掉」：给定目标 revision，比一份 release 清单与当前
# release 清单，印出只在当前那份里的对象（helm rollback 会删除它们）与工作负载镜像的变化。
#
# 为什么需要这一格：`helm rollback` 不是时间倒带，它是「目标 revision 与当前 release 的
# 三方合并」——目标里没有的对象会被删掉。release 从安装起没升过级时，唯一的回滚目标就是
# 安装那天：2026-10-19 实测 rev 1 渲染 57 个对象、当前 chart 69 个，回滚会删掉 12 个，
# 其中包括 `Secret/cogneva-secrets-oob`（带外凭证）。而「回滚从未跑过」这句话里读不出
# 这些——所以回滚脚本的第一段必须是差集清单，不是 `helm rollback` 本身。
#
# 只读：不执行 rollback、不 patch。退出码：
#   0 目标 revision 是当前对象集合的超集（回滚不删对象）；或这台集群上根本没有
#     release（apply 投递，判词 `no-release`）；或这个 release 装在别的 namespace
#     （判词 `release-elsewhere`，回滚问题在这个 namespace 里不适用）——都是可读的事实
#   1 有对象会被删除，或当前 revision 只有 1 个（没有回滚目标）
#   3 判不了（release 读不到、清单读不出来）
#
# 环境是多变的，所以「没有 release」必须**读出证据**，不能从「helm 命令失败了」推出来：
#   - helm 可用、点名这个 namespace、名单里没有 ⇒ 再看 `-A`，别处有就报 `release-elsewhere`；
#   - helm 不可用（没装 / kubeconfig 读不了）⇒ 退回集群里 helm 自己留下的 release
#     Secret（`sh.helm.release.v1.<name>.v*`，kubectl 原生，不依赖 helm）：有 ⇒ 确实
#     有 release 只是读不动（3）；没有 ⇒ 这台集群真的没有 release（0）；kubectl 也读不动
#     ⇒ 无从判断（3）。这样 apply 集群、helm 集群、没有 helm 的机器都不会被误报。
#
# 用法：
#   bash scripts/host/cogneva-rollback-blast-reading.sh            # 目标默认 rev-1
#   bash scripts/host/cogneva-rollback-blast-reading.sh 1          # 指定目标 revision
set -uo pipefail

# `--prometheus`：把同一份判词翻成文本暴露格式，交给宿主读数聚合器（面自己不开端口）。
# 这里**再调一次自己**再解析，而不是把中间量搬进这一段：两种输出必须永远说同一句话，
# 抄一遍就有两种口径。读不到（3）与任何意外退出都一条序列不印——只印 HELP 会让
# 「刚重启还没采到」与「生产者死了」在面板上同形。
if [ "${1:-}" = "--prometheus" ]; then
    self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
    out=$(bash "$self" 2>/dev/null); rc=$?
    case "$rc" in 0|1) ;; *) exit 3 ;; esac
    kv() { printf '%s\n' "$out" | sed -n "s/^$1=//p" | head -1; }
    numeric() { case "$1" in ''|*[!0-9]*) return 1 ;; *) return 0 ;; esac; }
    state="$(kv verdict)"
    [ -n "$state" ] || exit 3
    printf '# HELP helm_rollback_blast_asymmetry What the only available rollback target would delete or re-image.\n'
    printf '# TYPE helm_rollback_blast_asymmetry gauge\n'
    printf 'helm_rollback_blast_asymmetry{state="%s"} 1\n' "$state"
    # 两个数各自一个 gauge，不做成标签：标签上的数没法比较，也画不出趋势。
    d=$(kv deleted_objects); c=$(kv image_changes)
    if numeric "$d"; then
        printf '# HELP helm_rollback_deleted_objects Objects present in the current release but absent from the rollback target.\n'
        printf '# TYPE helm_rollback_deleted_objects gauge\n'
        printf 'helm_rollback_deleted_objects %s\n' "$d"
    fi
    if numeric "$c"; then
        printf '# HELP helm_rollback_image_changes Workload containers whose image the rollback target would change.\n'
        printf '# TYPE helm_rollback_image_changes gauge\n'
        printf 'helm_rollback_image_changes %s\n' "$c"
    fi
    exit "$rc"
fi

NS="${COGNEVA_NS:-cogneva}"
RELEASE="${COGNEVA_RELEASE:-cogneva}"
HELM="${COGNEVA_HELM:-}"
KUBECTL="${COGNEVA_KUBECTL:-}"
K3S_KUBECONFIG="${COGNEVA_K3S_KUBECONFIG:-/etc/rancher/k3s/k3s.yaml}"
# 参数只有三种形态：不给（目标默认 rev-1）、一个数字（指定目标 revision）、`--prometheus`
# （聚合器读的暴露格式）。**通配分支是这一族的守卫本体，不是顺手写的防御**：宿主读数
# 生产者不许自带服务端口，聚合器对每一行都跑一次 `--serve`，要求它按「用法不对」退 2；
# 少了这一支，`--serve` 会被当成目标 revision，走到 `target-not-a-number` 退 3，
# 那一格读起来像「读不到集群」而不是「它想开端口」。
case "${1:-}" in
    '')                TARGET="${COGNEVA_TARGET_REVISION:-}" ;;
    --prometheus)      TARGET="${COGNEVA_TARGET_REVISION:-}" ;;
    *[!0-9]*)          echo "usage: $0 [<revision>|--prometheus]" >&2; exit 2 ;;
    *)                 TARGET="$1" ;;
esac

# 只在成功时把 stdout 交出来：失败的候选可能已经印了半份清单。
try_helm() {
    local tmp rc
    tmp="$(mktemp)" || return 1
    "$@" >"$tmp" 2>/dev/null; rc=$?
    [ "$rc" -eq 0 ] && cat "$tmp"
    rm -f "$tmp"
    return "$rc"
}

helm_run() {
    # 与 cogneva-upgrade-path-reading.sh 同一套解析：本机 helm 读不了 ~/.kube/config，
    # 要用 sudo + k3s 的 admin kubeconfig。
    if [ -n "$HELM" ]; then
        command -v "$HELM" >/dev/null 2>&1 || return 127
        try_helm "$HELM" "$@"
        return $?
    fi
    if command -v helm >/dev/null 2>&1; then
        try_helm helm "$@" && return 0
    fi
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null \
        && [ -f "$K3S_KUBECONFIG" ]; then
        try_helm sudo -n env KUBECONFIG="$K3S_KUBECONFIG" helm "$@"
        return $?
    fi
    return 127
}

# helm 读不动时用集群里的 release Secret 作证——只读、不依赖 helm 是否装在这台机器上。
kubectl_run() {
    if [ -n "$KUBECTL" ]; then
        command -v "$KUBECTL" >/dev/null 2>&1 || return 127
        try_helm "$KUBECTL" "$@"
        return $?
    fi
    if command -v kubectl >/dev/null 2>&1; then
        try_helm kubectl "$@" && return 0
    fi
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null \
        && [ -f "$K3S_KUBECONFIG" ]; then
        try_helm sudo -n env KUBECONFIG="$K3S_KUBECONFIG" kubectl "$@"
        return $?
    fi
    return 127
}

if [ -n "${COGNEVA_CURRENT_REVISION+x}" ]; then
    current="$COGNEVA_CURRENT_REVISION"
else
    # `helm list` 跑成没跑成、与「跑成了但名单里没有这个 release」是两件事，分开判：
    # 前者是读不到（3），后者是这台集群**没有 release**（apply 投递）——回滚问题整条
    # 不适用，那是可读的事实，不是故障。旧实现把两者并成 `release-unreadable` 退 3，
    # 于是 `host_reading_producer_unreadable{producer="helm_rollback_blast"}` 在
    # apply 投递的集群上恒亮，把「这里本来就没有 release」报成「这个读数坏了」。
    listed="$(helm_run -n "$NS" list -o json 2>/dev/null)"; listed_rc=$?
    if [ "$listed_rc" -ne 0 ]; then
        # helm 读不动，不等于集群里没有 release。集群把 helm 自己的记账留在 Secret 里
        # （`sh.helm.release.v1.<name>.v<rev>`），那是不依赖 helm 二进制的证据：有 ⇒ 确实
        # 有 release 只是读不动（3）；没有 ⇒ 这台集群真的没有 release（0）；kubectl 也读
        # 不动 ⇒ 无从判断（3）。apply 集群、helm 集群、没装 helm 的机器都走得到这里。
        secrets="$(kubectl_run -n "$NS" get secret -o json 2>/dev/null)"; secrets_rc=$?
        if [ "$secrets_rc" -ne 0 ]; then
            echo "verdict=unreadable"
            echo "reason=no-helm-and-no-kubectl"
            exit 3
        fi
        revisions="$(printf '%s' "$secrets" | python3 -c 'import json,re,sys
rel=sys.argv[1]
try: d=json.load(sys.stdin)
except Exception: sys.exit(1)
items=(d.get("items") or []) if isinstance(d, dict) else []
pat=re.compile(r"^sh\.helm\.release\.v1\."+re.escape(rel)+r"\.v([0-9]+)$")
out=sorted({int(m.group(1)) for i in items if isinstance(i, dict)
            for m in [pat.match(str((i.get("metadata") or {}).get("name", "")))] if m})
print(",".join(str(n) for n in out))' "$RELEASE" 2>/dev/null)"
        if [ $? -ne 0 ]; then
            # 读到了字节却 parse 不动：这是「读不出来」，不能退化成「没有 release」。
            echo "verdict=unreadable"
            echo "reason=no-helm-and-kubectl-unparsable"
            exit 3
        fi
        if [ -n "$revisions" ]; then
            echo "verdict=unreadable"
            echo "reason=helm-unavailable-release-present"
            echo "release_revisions=$revisions"
            exit 3
        fi
        echo "verdict=no-release"
        echo "reason=no-helm-and-no-release-secret-in-namespace"
        exit 0
    fi
    current="$(printf '%s\n' "$listed" | python3 -c 'import json,sys
try: items=json.load(sys.stdin)
except Exception: sys.exit(1)
for it in items:
    if it.get("name")=="'"$RELEASE"'": print(it.get("revision","")); break')"
    parsed_rc=$?
    if [ "$parsed_rc" -ne 0 ]; then
        # 读到了字节却 parse 不动：这是「读不出来」，不能退化成「没有 release」。
        echo "verdict=unreadable"
        echo "reason=release-list-unparsable"
        exit 3
    fi
    if [ -z "$current" ]; then
        # 这个 namespace 里没有，不等于集群里没有：装到别处是另一件事，别说成「没有 release」。
        everywhere="$(helm_run list -A -o json 2>/dev/null)"; everywhere_rc=$?
        elsewhere=""
        if [ "$everywhere_rc" -eq 0 ]; then
            elsewhere="$(printf '%s\n' "$everywhere" | python3 -c 'import json,sys
try: items=json.load(sys.stdin)
except Exception: sys.exit(1)
for it in items:
    if it.get("name")=="'"$RELEASE"'":
        print("%s/rev-%s" % (it.get("namespace", "?"), it.get("revision", "?")))' 2>/dev/null)"
            if [ $? -ne 0 ]; then
                elsewhere=""; everywhere_rc=1
            fi
        fi
        if [ -n "$elsewhere" ]; then
            echo "verdict=release-elsewhere"
            echo "reason=release-lives-in-another-namespace"
            echo "release_in=$elsewhere"
            exit 0
        fi
        echo "verdict=no-release"
        if [ "$everywhere_rc" -eq 0 ]; then
            echo "reason=no-helm-release-in-any-namespace"
        else
            # `-A` 读不动（RBAC / 老 helm）：本 namespace 之外有没有，老实说不知道。
            echo "reason=no-helm-release-in-namespace"
            echo "elsewhere=unknown"
        fi
        exit 0
    fi
fi

if [ -z "$TARGET" ]; then
    case "$current" in
        ''|*[!0-9]*) echo "verdict=unreadable"; echo "reason=revision-not-a-number"; exit 3 ;;
    esac
    TARGET=$((current - 1))
fi

echo "current_revision=$current"
echo "target_revision=$TARGET"

case "$current" in ''|*[!0-9]*) echo "verdict=unreadable"; echo "reason=revision-not-a-number"; exit 3 ;; esac
case "$TARGET" in ''|*[!0-9]*) echo "verdict=unreadable"; echo "reason=target-not-a-number"; exit 3 ;; esac

if [ "$TARGET" -lt 1 ]; then
    echo "deleted_objects=0"
    echo "image_changes=0"
    echo "verdict=no-target"
    echo "reason=no-earlier-revision"
    exit 1
fi

if [ -n "${COGNEVA_CURRENT_MANIFEST_FILE+x}" ]; then
    current_manifest="$COGNEVA_CURRENT_MANIFEST_FILE"
else
    current_manifest="$(mktemp)" || { echo "verdict=unreadable"; echo "reason=mktemp-failed"; exit 3; }
    if ! helm_run -n "$NS" get manifest "$RELEASE" --revision "$current" >"$current_manifest" 2>/dev/null; then
        echo "verdict=unreadable"; echo "reason=current-manifest-unreadable"; exit 3
    fi
fi
if [ -n "${COGNEVA_TARGET_MANIFEST_FILE+x}" ]; then
    target_manifest="$COGNEVA_TARGET_MANIFEST_FILE"
else
    target_manifest="$(mktemp)" || { echo "verdict=unreadable"; echo "reason=mktemp-failed"; exit 3; }
    if ! helm_run -n "$NS" get manifest "$RELEASE" --revision "$TARGET" >"$target_manifest" 2>/dev/null; then
        echo "verdict=unreadable"; echo "reason=target-manifest-unreadable"; exit 3
    fi
fi

python3 - "$current_manifest" "$target_manifest" <<'PYEOF'
import sys

current_path, target_path = sys.argv[1:3]

try:
    import yaml
except ImportError:
    print("verdict=unreadable")
    print("reason=pyyaml-missing")
    sys.exit(3)

def load(path):
    try:
        with open(path, "r", encoding="utf-8") as fh:
            docs = list(yaml.safe_load_all(fh))
    except Exception:
        return None
    return [d for d in docs if isinstance(d, dict) and d.get("kind")
            and (d.get("metadata") or {}).get("name")]

cur = load(current_path)
tgt = load(target_path)
if cur is None or tgt is None:
    print("verdict=unreadable")
    print("reason=manifest-unparsable")
    sys.exit(3)

def ident(d):
    return (d["kind"], d["metadata"]["name"])

cur_ids = {ident(d): d for d in cur}
tgt_ids = {ident(d): d for d in tgt}

deleted = [k for k in cur_ids if k not in tgt_ids]
for kind, name in sorted(deleted):
    print("deleted=%s/%s" % (kind, name))

# 镜像：只在两边都有的工作负载上比。rollback 会把 tag 换回目标那份记的值。
def images(d):
    out = {}
    spec = d.get("spec") or {}
    pod = ((spec.get("template") or {}).get("spec") or {})
    for c in pod.get("containers") or []:
        if isinstance(c, dict) and c.get("name"):
            out[c["name"]] = c.get("image", "")
    # CronJob 多一层 jobTemplate
    jt = ((spec.get("jobTemplate") or {}).get("spec") or {})
    for c in ((jt.get("template") or {}).get("spec") or {}).get("containers") or []:
        if isinstance(c, dict) and c.get("name") and c.get("image"):
            out[c["name"]] = c.get("image", "")
    return out

changes = []
for key, cdoc in cur_ids.items():
    if key not in tgt_ids:
        continue
    cimg = images(cdoc)
    timg = images(tgt_ids[key])
    for cname, cval in sorted(cimg.items()):
        tval = timg.get(cname)
        if tval is not None and tval != cval:
            changes.append((key[0], key[1], cname, cval, tval))
for kind, name, cname, cval, tval in changes:
    print("image_change=%s/%s %s from=%s to=%s" % (kind, name, cname, cval, tval))

print("objects_current=%d" % len(cur_ids))
print("objects_target=%d" % len(tgt_ids))
print("deleted_objects=%d" % len(deleted))
print("image_changes=%d" % len(changes))
if deleted:
    print("verdict=deletes-objects")
    sys.exit(1)
print("verdict=clean")
sys.exit(0)
PYEOF
