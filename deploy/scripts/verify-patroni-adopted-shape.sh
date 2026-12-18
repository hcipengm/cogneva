#!/usr/bin/env bash
# reads: deploy/observability/patroni/patroni.yaml subject
# lane: self-hosted
# deps: cluster
# Judge that the patroni objects a delivery source would emit equal the live
# ones — on the fields that source declares — before anyone claims the first
# emit needs no window.
#
# Why this exists: the live patroni data plane was installed by hand, and the
# spec (A31) fixes what it must be: two replicas, `postgres` and
# `postgres-nodeport` selecting `role=primary`, the old postgres StatefulSet at
# zero. A renderer that emits a *different* shape of the same object does not
# fail the build: the API server refuses the immutable fields (clusterIP,
# a StatefulSet's volumeClaimTemplates, a Job's template) and a rollout job
# reads that refusal as a failed revision. So the first emit is compared here
# first, field by field.
#
# The comparison is subsumption, not equality of the whole object: every field
# the source declares must equal the live value, and fields the source leaves
# out are the server's to assign (clusterIP/clusterIPs/ipFamilies/nodePort,
# uid/resourceVersion/generation/creationTimestamp/managedFields, status).
# That is the same direction `kubectl apply` reads a manifest.
#
# The object set is checked as well: a live Service whose selector names the
# patroni pods must appear in the source. The live `postgres` Service has no
# repository manifest at all today, and a set that forgets it would delete a
# name every client resolves.
#
# Usage:
#   deploy/scripts/verify-patroni-adopted-shape.sh
#       compare against `deploy/observability/patroni/patroni.yaml`
#   deploy/scripts/verify-patroni-adopted-shape.sh --rendered <file|dir>
#       compare against the renderer's output (multi-document YAML)
#
# Exit: 0 equal / 1 differences (each named) / 4 not judged (量不到：no kubectl,
# namespace unreachable, source unreadable). 4 is never a pass.
set -u
cd "$(git rev-parse --show-toplevel)" || exit 4

namespace="${COGNEVA_NAMESPACE:-cogneva}"
source_path="deploy/observability/patroni/patroni.yaml"
if [ ! -e "$source_path" ] && [ -f deploy/scripts/lib/rendered-cache.sh ]; then
    # shellcheck source=lib/rendered-cache.sh
    source deploy/scripts/lib/rendered-cache.sh
    ensure_rendered "$(pwd)" >/dev/null 2>&1 || true
fi
mode=manifest
while [ "$#" -gt 0 ]; do
    case "$1" in
    --rendered) source_path="$2"; mode=rendered; shift 2 ;;
    --namespace) namespace="$2"; shift 2 ;;
    *) echo "verify-patroni-adopted-shape: 不认识的参数 $1" >&2; exit 4 ;;
    esac
done

if ! command -v kubectl >/dev/null 2>&1; then
    echo "verify-patroni-adopted-shape: 没有 kubectl；这一格只在平台宿主上判（exit 4）" >&2
    exit 4
fi
if ! kubectl -n "$namespace" get service postgres -o name >/dev/null 2>&1; then
    echo "verify-patroni-adopted-shape: 读不到 ${namespace} 里的 patroni 对象；量不到不是相等（exit 4）" >&2
    exit 4
fi
[ -e "$source_path" ] || { echo "verify-patroni-adopted-shape: 源不在：$source_path（exit 4）" >&2; exit 4; }

COGNEVA_PATRONI_SOURCE="$source_path" COGNEVA_PATRONI_NAMESPACE="$namespace" COGNEVA_PATRONI_MODE="$mode" python3 -I - <<'PY'
import os, subprocess, sys
import yaml

source_path = os.environ["COGNEVA_PATRONI_SOURCE"]
namespace = os.environ["COGNEVA_PATRONI_NAMESPACE"]
mode = os.environ.get("COGNEVA_PATRONI_MODE", "manifest")

# Fields the API server assigns. A source that declares them is compared on
# them; a source that leaves them out is not asking the live object to match.
SERVER_ASSIGNED = {
    "metadata": ["uid", "resourceVersion", "generation", "creationTimestamp", "managedFields", "selfLink"],
    "spec": ["clusterIP", "clusterIPs", "ipFamilies", "ipFamilyPolicy"],
}

def docs(path):
    if os.path.isdir(path):
        out = []
        for name in sorted(os.listdir(path)):
            if name.endswith((".yaml", ".yml")):
                out.extend(docs(os.path.join(path, name)))
        return out
    with open(path, encoding="utf-8") as f:
        return [d for d in yaml.safe_load_all(f) if isinstance(d, dict) and d.get("kind")]

def live(kind, name):
    run = subprocess.run(
        ["kubectl", "-n", namespace, "get", kind, name, "-o", "yaml"],
        capture_output=True, text=True)
    if run.returncode != 0:
        return None
    return yaml.safe_load(run.stdout)

def flatten(doc):
    """kubectl returns a List wrapper for a collection; unwrap it."""
    if isinstance(doc, dict) and doc.get("kind") == "List":
        return [d for d in doc.get("items") or [] if isinstance(d, dict)]
    return [doc] if isinstance(doc, dict) else []

def live_selector_services():
    run = subprocess.run(
        ["kubectl", "-n", namespace, "get", "services", "-o", "yaml"],
        capture_output=True, text=True)
    if run.returncode != 0:
        return None
    out = []
    for doc in (d for raw in yaml.safe_load_all(run.stdout) for d in flatten(raw)):
        if not isinstance(doc, dict) or doc.get("kind") != "Service":
            continue
        sel = (doc.get("spec") or {}).get("selector") or {}
        if sel.get("application") == "patroni":
            out.append(doc)
    return out

def strip(obj, kind_of):
    """Drop server-assigned fields the source does not declare."""
    if not isinstance(obj, dict):
        return obj
    obj = dict(obj)
    if kind_of == "meta" and "metadata" in obj and isinstance(obj["metadata"], dict):
        obj["metadata"] = {k: v for k, v in obj["metadata"].items() if k not in SERVER_ASSIGNED["metadata"]}
    if kind_of == "spec" and "spec" in obj and isinstance(obj["spec"], dict):
        obj["spec"] = {k: v for k, v in obj["spec"].items() if k not in SERVER_ASSIGNED["spec"]}
    return obj

def parse_embedded(value):
    """A ConfigMap value that is itself a YAML document is compared as one."""
    if not isinstance(value, str) or ":" not in value:
        return None
    try:
        doc = yaml.safe_load(value)
    except Exception:
        return None
    return doc if isinstance(doc, dict) else None

# 运行期回路拥有的字段：请求/上限由资源治理回路按实测抬起，渲染器声明的初值与
# 现场不相等是**正常**的（回路只升不降）。它们不进相等判据，只在末尾点名一句，
# 免得一份永远红的门被关掉。
LOOP_OWNED = ("resources.requests.", "resources.limits.")

def loop_owned(path):
    return any(part in path for part in LOOP_OWNED)

def compare(path, src, got, out):
    if loop_owned(path):
        return
    if isinstance(src, str) and isinstance(got, str):
        a, b = parse_embedded(src), parse_embedded(got)
        if a is not None and b is not None:
            compare(path, a, b, out)
            return
    if isinstance(src, dict):
        if not isinstance(got, dict):
            out.append(f"{path}: 源是对象，活对象不是")
            return
        for key, value in src.items():
            if key not in got:
                out.append(f"{path}.{key}: 源声明了，活对象没有")
            else:
                compare(f"{path}.{key}", value, got[key], out)
    elif isinstance(src, list):
        if not isinstance(got, list):
            out.append(f"{path}: 源是列表，活对象不是")
            return
        if src and isinstance(src[0], dict) and "name" in src[0]:
            got_by_name = {g.get("name"): g for g in got if isinstance(g, dict)}
            for item in src:
                name = item.get("name")
                if name not in got_by_name:
                    out.append(f"{path}[{name}]: 源声明了，活对象没有")
                else:
                    compare(f"{path}[{name}]", item, got_by_name[name], out)
        else:
            for index, item in enumerate(src):
                if index >= len(got):
                    out.append(f"{path}[{index}]: 源声明了，活对象没有")
                else:
                    compare(f"{path}[{index}]", item, got[index], out)
    else:
        if src != got:
            a, b = repr(src), repr(got)
            if len(a) > 120 or len(b) > 120:
                a, b = a[:117] + "...", b[:117] + "..."
            out.append(f"{path}: 源={a} 活对象={b}")

source = docs(source_path)
if not source:
    print(f"verify-patroni-adopted-shape: 源里一个对象都没读到：{source_path}（exit 4）", file=sys.stderr)
    sys.exit(4)

services = live_selector_services()
if services is None:
    print("verify-patroni-adopted-shape: 读不到 Service 全集；量不到不是相等（exit 4）", file=sys.stderr)
    sys.exit(4)

def by_identity(docs_list, kind, name):
    for d in docs_list:
        if d.get("kind") == kind and (d.get("metadata") or {}).get("name") == name:
            return d
    return None

def compare_one(kind, name, src_doc, got):
    if src_doc is None:
        return f"{kind}/{name}: 源里没有发射它，而它是现场的一部分（一次 apply 不会删它，但交付面就没有声明它的形状）"
    if got is None:
        return f"{kind}/{name}: 活对象不存在"
    if kind == "Secret":
        # Secret 的值由安装期写入；名字与键集是形状，值不比。
        return None
    diffs = []
    compare(f"{kind}/{name}", strip(strip(src_doc, "meta"), "spec"), strip(strip(got, "meta"), "spec"), diffs)
    return None if not diffs else f"{kind}/{name}: " + "; ".join(diffs)

problems = []
declared = {(d.get("kind"), (d.get("metadata") or {}).get("name")) for d in source}

if mode == "rendered":
    # 渲染流是整份交付物；这里只判数据面：现场带 patroni 选择器的 Service、
    # StatefulSet/patroni、ConfigMap/patroni-config、Secret/patroni-credentials。
    # 其余对象（应用工作负载）不归 adopted-shape 判——它们的漂移是部署器与回路的事。
    # The credential Secret is written at install by the bootstrap (the platform's
    # zero-credentials rule: no Secret is rendered), so it is not part of what the
    # renderer must emit; its live presence is the install's business.
    live_set = [("StatefulSet", "patroni"), ("ConfigMap", "patroni-config")]
    for svc in services:
        live_set.append(("Service", (svc.get("metadata") or {}).get("name")))
    for kind, name in live_set:
        problem = compare_one(kind, name, by_identity(source, kind, name), live(kind, name))
        if problem:
            problems.append(problem)
    # 旧形状不许再出现在渲染流里（A31：旧 postgres StatefulSet 0 副本、Service 的
    # selector 跟 `role=primary`）。判 Service/postgres 看的是 selector：带 patroni
    # 选择器的那一份是收养对象，合法；带 `app.kubernetes.io/name=postgres` 的那份是
    # chart 的旧形状，退役。
    for d in source:
        kind = d.get("kind")
        name = (d.get("metadata") or {}).get("name")
        if kind == "StatefulSet" and name == "postgres":
            problems.append(f"{kind}/{name}: 渲染流仍发射旧 postgres 数据面形状（A31 已判它退役）")
        elif kind == "Service" and name == "postgres":
            selector = (d.get("spec") or {}).get("selector") or {}
            if selector.get("application") != "patroni" or selector.get("role") != "primary":
                problems.append(
                    f"{kind}/{name}: 渲染流发射的 postgres Service selector={selector}"
                    "，不是 A31 说的 `role=primary`（chart 的旧形状退役）")
        elif kind == "Job" and name == "cogneva-db-role-bootstrap":
            problems.append(f"{kind}/{name}: 渲染流仍发射旧 postgres 数据面形状（A31 已判它退役）")
else:
    for d in source:
        kind = d.get("kind")
        name = (d.get("metadata") or {}).get("name")
        got = live(kind, name)
        if kind == "Secret":
            if got is None:
                problems.append(f"{kind}/{name}: 活对象不存在")
            continue
        if got is None:
            problems.append(f"{kind}/{name}: 活对象不存在")
            continue
        compare(f"{kind}/{name}", strip(strip(d, "meta"), "spec"), strip(strip(got, "meta"), "spec"), problems)
    for svc in services:
        name = (svc.get("metadata") or {}).get("name")
        if ("Service", name) not in declared:
            problems.append(f"Service/{name}: 活对象带 patroni 选择器，但源里没有它（孤儿对象会被一次 apply 删掉名字）")

compared = len(live_set) if mode == "rendered" else len(declared)
if problems:
    print(f"verify-patroni-adopted-shape: {len(problems)} 处与现场不一致（比了 {compared} 个对象）：", file=sys.stderr)
    for problem in problems:
        print(f"  {problem}", file=sys.stderr)
    sys.exit(1)
print(f"verify-patroni-adopted-shape: {compared} 个对象与现场逐字段相等（clusterIP 等 server-assigned 字段与 resources.* 这类回路拥有的字段除外）")
PY
