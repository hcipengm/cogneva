#!/usr/bin/env bash
# lane: static
# `deploy/scripts/verify-patroni-adopted-shape.sh` 的离线标本：假 kubectl 固定
# 四种判词——逐字段相等（0）、有一处漂移（1 并点名）、源里没有的孤儿 Service
# （1 并点名）、读不到集群（4）。
#
# 判据的方向是「源声明的字段必须在活对象里相等，源没声明的 server-assigned 字段
# 不比」：夹具里因此有 clusterIP/resourceVersion 这类活的脏字段，用来证明它们
# 不会把相等的对象判成漂移。
#
# 源用 `--rendered` 给：仓库里的 `deploy/observability/patroni/patroni.yaml` 本身缺 live 那个
# 孤儿 `Service/postgres`，直接拿它当源，判词必然是「不一致」；这里构造一份与
# live 相等的源来判 0。
set -u
root=$(git rev-parse --show-toplevel)
cd "$root" || exit 1
bash "$root/deploy/scripts/lib/rendered-cache.sh" --ensure "$root" >/dev/null 2>&1 || true
script="$root/deploy/scripts/verify-patroni-adopted-shape.sh"
[ -f "$script" ] || { echo "FAIL: 脚本不在：$script" >&2; exit 1; }

fx=$(mktemp -d)
trap 'rm -rf "${fx}"' EXIT

# 假 kubectl：把预置的 YAML 原样印出来。
mkdir -p "${fx}/bin"
cat >"${fx}/bin/kubectl" <<'SH'
#!/bin/sh
args=""
while [ "$#" -gt 0 ]; do
    case "$1" in
    -n) shift 2 ;;
    get) shift ;;
    -o) shift 2 ;;
    *) args="${args} $1"; shift ;;
    esac
done
# shellcheck disable=SC2086
set -- ${args}
if [ "$#" -eq 1 ] && [ "$1" = "services" ]; then
    cat "${FAKE_DIR}/services.yaml"
    exit 0
fi
[ "$#" -ge 2 ] || exit 1
kind=$(printf '%s' "$1" | tr 'A-Z' 'a-z')
name="$2"
f="${FAKE_DIR}/${kind}-${name}.yaml"
[ -f "$f" ] || { echo "Error from server (NotFound): ${kind} ${name} not found" >&2; exit 1; }
cat "$f"
SH
chmod +x "${fx}/bin/kubectl"

# 从仓库的 patroni 清单构造 live 与源：live 多一个孤儿 `Service/postgres`（它是
# 现场手建的、仓库无清单的那个），源也带上它，于是这一对是“相等”的标本。
python3 -I - "$root/deploy/observability/patroni/patroni.yaml" "$fx" <<'PY'
import os, sys, yaml
src, out = sys.argv[1], sys.argv[2]
docs = [d for d in yaml.safe_load_all(open(src, encoding='utf-8')) if d]
orphan = {
    'apiVersion': 'v1', 'kind': 'Service',
    'metadata': {'name': 'postgres', 'namespace': 'cogneva'},
    'spec': {'selector': {'application': 'patroni', 'cluster-name': 'cogneva-pg2', 'role': 'primary'},
             'ports': [{'name': 'postgres', 'port': 5432, 'targetPort': 5432}]},
}
live_dir = os.path.join(out, 'live')
os.makedirs(live_dir, exist_ok=True)
services = []
equal = []
for d in docs:
    kind = d['kind']; name = d['metadata']['name']
    live = yaml.safe_load(yaml.safe_dump(d))
    live['metadata']['uid'] = 'x'
    live['metadata']['resourceVersion'] = '9'
    live['metadata']['creationTimestamp'] = '2026-01-01T00:00:00Z'
    live['metadata']['annotations'] = {'kubectl.kubernetes.io/last-applied-configuration': '{}'}
    if kind == 'Service':
        live['spec']['clusterIP'] = '10.43.0.1'
        live['spec']['clusterIPs'] = ['10.43.0.1']
        services.append(live)
    if kind == 'Secret':
        live['data'] = {'k': 'eA=='}
    with open(os.path.join(live_dir, f'{kind.lower()}-{name}.yaml'), 'w', encoding='utf-8') as f:
        yaml.safe_dump(live, f)
    equal.append(yaml.safe_load(yaml.safe_dump(d)))
services.append(orphan)
equal.append(orphan)
with open(os.path.join(live_dir, 'service-postgres.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump(orphan, f)
with open(os.path.join(live_dir, 'services.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump({'apiVersion': 'v1', 'kind': 'List', 'items': services}, f)
with open(os.path.join(out, 'source.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump_all(equal, f)
PY

run() { PATH="${fx}/bin:$PATH" FAKE_DIR="$fx/$1" bash "$script" --rendered "${fx}/$2"; }

cp -r "${fx}/live" "${fx}/live-equal"
run live-equal source.yaml >/dev/null 2>"${fx}/err0"
rc=$?
[ "$rc" -eq 0 ] || { echo "FAIL 相等对象应退 0，实得 $rc: $(cat "${fx}/err0")" >&2; exit 1; }
echo "ok   相等（server-assigned 字段不比）"

# 漂移：把一个 Service 的 selector 改掉。
cp -r "${fx}/live" "${fx}/live-drift"
python3 -I - "${fx}/live-drift" <<'PY'
import os, sys, yaml
d = os.path.join(sys.argv[1], 'service-postgres-nodeport.yaml')
doc = yaml.safe_load(open(d, encoding='utf-8'))
doc['spec']['selector']['role'] = 'replica'
yaml.safe_dump(doc, open(d, 'w', encoding='utf-8'))
PY
run live-drift source.yaml >/dev/null 2>"${fx}/err1"
rc=$?
[ "$rc" -eq 1 ] || { echo "FAIL 漂移应退 1，实得 $rc: $(cat "${fx}/err1")" >&2; exit 1; }
grep -q "selector.role" "${fx}/err1" || { echo "FAIL 漂移没点名 selector.role: $(cat "${fx}/err1")" >&2; exit 1; }
echo "ok   漂移点名 selector.role"

# 孤儿：活的集合里多一个源没有的 patroni Service。
cp -r "${fx}/live" "${fx}/live-orphan"
python3 -I - "${fx}/live-orphan" <<'PY'
import os, sys, yaml
p = os.path.join(sys.argv[1], 'services.yaml')
doc = yaml.safe_load(open(p, encoding='utf-8'))
doc['items'].append({'apiVersion': 'v1', 'kind': 'Service',
                     'metadata': {'name': 'postgres-orphan'},
                     'spec': {'selector': {'application': 'patroni', 'role': 'primary'}}})
yaml.safe_dump(doc, open(p, 'w', encoding='utf-8'))
PY
run live-orphan source.yaml >/dev/null 2>"${fx}/err2"
rc=$?
[ "$rc" -eq 1 ] || { echo "FAIL 孤儿 Service 应退 1，实得 $rc: $(cat "${fx}/err2")" >&2; exit 1; }
grep -q "Service/postgres-orphan" "${fx}/err2" || { echo "FAIL 孤儿没点名: $(cat "${fx}/err2")" >&2; exit 1; }
echo "ok   孤儿 Service 点名"

# 读不到集群：没有 kubectl。
PATH=/usr/bin:/bin bash "$script" --rendered "${fx}/source.yaml" >/dev/null 2>"${fx}/err3"
rc=$?
[ "$rc" -eq 4 ] || { echo "FAIL 没有 kubectl 应退 4，实得 $rc" >&2; exit 1; }
grep -q "exit 4" "${fx}/err3" || { echo "FAIL 没说明为什么判不了" >&2; exit 1; }
echo "ok   没有 kubectl 是未判（4）"

# --- 渲染流模式：只判数据面，且旧形状不许出现 ------------------------------
# `--rendered` 给的是整份交付流；这里只该判 patroni 数据面，其余应用对象不归这一门。
python3 -I - "${fx}/live" "${fx}" <<'PY'
import os, sys, yaml
live_dir, out = sys.argv[1], sys.argv[2]
docs = []
for name in sorted(os.listdir(live_dir)):
    if name == 'services.yaml' or not name.endswith('.yaml'):
        continue
    docs.append(yaml.safe_load(open(os.path.join(live_dir, name), encoding='utf-8')))
with open(os.path.join(out, 'render-equal.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump_all(docs, f)
missing = [d for d in docs if not (d.get('kind') == 'StatefulSet' and d['metadata']['name'] == 'patroni')]
with open(os.path.join(out, 'render-missing.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump_all(missing, f)
retired = yaml.safe_load(yaml.safe_dump(docs))
for d in retired:
    if d.get('kind') == 'Service' and d['metadata']['name'] == 'postgres':
        d['spec']['selector'] = {'app.kubernetes.io/name': 'postgres'}
with open(os.path.join(out, 'render-retired.yaml'), 'w', encoding='utf-8') as f:
    yaml.safe_dump_all(retired, f)
PY
run_render() { PATH="${fx}/bin:$PATH" FAKE_DIR="${fx}/$1" bash "$script" --rendered "${fx}/$2"; }

run_render live render-equal.yaml >/dev/null 2>"${fx}/errR0"
rc=$?
[ "$rc" -eq 0 ] || { echo "FAIL 渲染流与现场相等应退 0，实得 $rc: $(cat "${fx}/errR0")" >&2; exit 1; }
echo "ok   渲染流模式：数据面相等退 0"

run_render live render-missing.yaml >/dev/null 2>"${fx}/errR1"
rc=$?
[ "$rc" -eq 1 ] || { echo "FAIL 渲染流缺 patroni 应退 1，实得 $rc" >&2; exit 1; }
grep -q "StatefulSet/patroni" "${fx}/errR1" || { echo "FAIL 缺的 patroni 没点名: $(cat "${fx}/errR1")" >&2; exit 1; }
echo "ok   渲染流模式：缺 patroni 点名"

run_render live render-retired.yaml >/dev/null 2>"${fx}/errR2"
rc=$?
[ "$rc" -eq 1 ] || { echo "FAIL 旧 Service/postgres 形状应退 1，实得 $rc" >&2; exit 1; }
grep -q "旧形状退役" "${fx}/errR2" || { echo "FAIL 旧 Service 形状没点名: $(cat "${fx}/errR2")" >&2; exit 1; }
echo "ok   渲染流模式：旧 Service 形状点名"

echo "verify-patroni-adopted-shape: all checks passed"
