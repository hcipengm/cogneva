#!/usr/bin/env bash
# 部署拓扑交付门禁（CC37 / A44 / A45）。
#
# 应用拓扑只有一份正本：`crates/cogneva/src/render/` 的 typed renderer。仓里不再
# 保留 deploy/k3s、deploy/k8s 的渲染派生静态清单，所以旧的「chart 渲染 vs 静态
# 清单字段级 parity」比对面已经退场。现在这条门判的是交付链本身：
#   1. 静态树干净：没有派生清单、没有静态 PV/PVC（由 sync-static-manifests.sh 判）；
#   2. 现场渲染链跑得通：每个 profile 都能从当前渲染器与 deploy/assets 渲出一整棵；
#   3. 渲染结果自洽：每份 profile 非空、同一 kind/name 不重复、不携带 Secret 对象。
#
# 用法：bash deploy/scripts/check-deploy-parity.sh [仓库根目录]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
[ "${1:-}" = "" ] || ROOT="$1"
ROOT="$(cd "$ROOT" && pwd)"
cd "$ROOT"

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

bash "${SCRIPT_DIR}/sync-static-manifests.sh" --check "$ROOT"

# shellcheck source=lib/rendered-cache.sh
source "${SCRIPT_DIR}/lib/rendered-cache.sh"
ensure_rendered "$ROOT" || exit 2

python3 - "$ROOT/deploy/rendered" <<'PYEOF'
import pathlib, sys, yaml

root = pathlib.Path(sys.argv[1])
try:
    import yaml
except ImportError:
    sys.exit("缺少依赖：PyYAML")

profiles = sorted(p for p in root.iterdir() if p.is_dir())
if not profiles:
    sys.exit("FAIL: deploy/rendered 下一个 profile 都没有——现场渲染没有产出")

total = 0
kinds = set()
problems = []
for profile in profiles:
    seen = set()
    files = sorted(profile.glob("*.yaml"))
    if not files:
        problems.append(f"{profile.name}: 渲染目录为空")
        continue
    count = 0
    for yml in files:
        try:
            docs = list(yaml.safe_load_all(yml.read_text()))
        except Exception as exc:
            problems.append(f"{profile.name}/{yml.name}: 不是可读 YAML（{exc}）")
            continue
        for doc in docs:
            if not isinstance(doc, dict) or not doc.get("kind"):
                continue
            meta = doc.get("metadata") or {}
            key = (doc["kind"], meta.get("name"))
            if key in seen:
                problems.append(f"{profile.name}: 同名资源重复 {key[0]}/{key[1]}")
            seen.add(key)
            if doc["kind"] == "Secret":
                problems.append(f"{profile.name}: 渲染产物携带 Secret 对象 {meta.get('name')}（密钥由安装期生成）")
            count += 1
            kinds.add(doc["kind"])
    if count == 0:
        problems.append(f"{profile.name}: 渲染出 0 个对象")
    total += count

if problems:
    print("FAIL: 交付渲染树不自洽：", file=sys.stderr)
    for p in problems:
        print(f"  - {p}", file=sys.stderr)
    sys.exit(1)
print(f"PARITY OK：{total} 个资源 / {len(kinds)} 类 / {len(profiles)} 个 profile（静态树无派生副本，渲染器现场生成）")
PYEOF
