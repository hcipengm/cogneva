#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# A45: one image input for every container that runs cogneva code.
#
# The delivery takes the CI-green revision as one value; the chart, the values and
# the profiles are not a second source. This gate reads the manifests that are
# about to be applied (or the live pods) and reds when two cogneva tags are in
# play -- a floating `local` next to the revision is exactly the shape that makes
# "which code is running" unreadable.
#
# Usage:
#   check-single-cogneva-image.sh --image REPO:TAG --rendered FILE|DIR
#   check-single-cogneva-image.sh --image REPO:TAG --live
# Exit: 0 one tag / 1 two or more (each named) / 3 unreadable input / 4 not judged (live cluster unreachable)
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../.." && pwd)"
image=""; rendered=""; live=0
while [ "$#" -gt 0 ]; do
    case "$1" in
        --image) image="${2:-}"; shift 2 ;;
        --rendered) rendered="${2:-}"; shift 2 ;;
        --live) live=1; shift ;;
        *) echo "usage: $0 --image REPO:TAG (--rendered FILE|DIR | --live)" >&2; exit 3 ;;
    esac
done
[ -n "${image}" ] || { echo "缺少 --image REPO:TAG：这份清单要统一到的唯一镜像" >&2; exit 3; }
ref="${image##*/}"
case "${ref}" in
    *@sha256:*) : ;;
    *:*) tag="${ref##*:}"; case "${tag}" in local|latest|"") echo "浮动 tag ${tag:-<none>} 不是可钉住的 CI revision：先固定唯一输入（exit 1）" >&2; exit 1 ;; esac ;;
    *) echo "image 没有 tag：先固定唯一输入（exit 1）" >&2; exit 1 ;;
esac
want_tag="${image##*:}"
report="$(mktemp)"; trap 'rm -f "${report}"' EXIT
if [ "${live}" = 1 ]; then
    kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
    namespace="${COGNEVA_NAMESPACE:-cogneva}"
    # shellcheck disable=SC2086
    if ! ${kubectl_bin} get pods -n "${namespace}" -o json >"${report}.pods" 2>/dev/null; then
        echo "读不到 ${namespace} 的 Pod：量不到不是一致（exit 4）" >&2
        exit 4
    fi
    rendered="${report}.pods"
elif [ -n "${rendered}" ]; then
    if [ ! -e "${rendered}" ]; then
        echo "清单不在：${rendered}（exit 3）" >&2
        exit 3
    fi
else
    echo "要么给 --rendered，要么给 --live" >&2
    exit 3
fi
python3 -I - "${image}" "${want_tag}" "${rendered}" <<'PY'
import json, os, sys, yaml
image, want_tag, path = sys.argv[1:4]
files = []
if os.path.isdir(path):
    for name in sorted(os.listdir(path)):
        if name.endswith((".yaml", ".yml")):
            files.append(os.path.join(path, name))
else:
    files.append(path)
found = {}
def walk(obj, where):
    if isinstance(obj, dict):
        meta = obj.get("metadata") or {}
        if meta.get("name"):
            where = f"{obj.get('kind', where.split('/')[0])}/{meta['name']}"
        img = obj.get("image")
        if isinstance(img, str) and "cogneva" in img.rsplit(":", 1)[0].rsplit("/", 1)[-1]:
            tag = img.rsplit(":", 1)[1] if ":" in img.rsplit("/", 1)[-1] else ""
            found.setdefault(tag, []).append(f"{where} {img}")
        for v in obj.values():
            walk(v, where)
    elif isinstance(obj, list):
        for v in obj:
            walk(v, where)
for f in files:
    try:
        docs = list(yaml.safe_load_all(open(f)))
    except Exception as e:
        print(f"读不懂 {f}: {e}", file=sys.stderr); sys.exit(3)
    for d in docs:
        if not isinstance(d, dict):
            continue
        name = ((d.get("metadata") or {}).get("name")) or "?"
        walk(d, f"{d.get('kind','?')}/{name}")
if not found:
    print(f"没有找到跑 cogneva 代码的容器：清单里一个 cogneva 镜像都没有（exit 3）", file=sys.stderr)
    sys.exit(3)
bad = [t for t in found if t != want_tag]
for tag in sorted(found):
    mark = "ok " if tag == want_tag else "RED"
    print(f"{mark} tag={tag or '<none>'} ({len(found[tag])} 个容器)")
    if tag != want_tag:
        for line in found[tag][:5]:
            print(f"     {line}")
if bad:
    if len(found) == 1:
        print(f"FAIL: 清单里的 cogneva tag 是 {bad[0]!r}，唯一输入是 {want_tag!r}", file=sys.stderr)
    else:
        print(f"FAIL: cogneva 镜像出现了 {len(found)} 个 tag（唯一输入 {want_tag}）：{', '.join(sorted(found))}", file=sys.stderr)
    sys.exit(1)
print(f"OK: 所有 cogneva 容器同一个 tag {want_tag}（{sum(found.values(), []) and sum(len(v) for v in found.values())} 个）")
PY
