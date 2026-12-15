#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# principle: feedback_a_new_rule_lands_in_three_places_and_the_render_freshness_gate_names_the_one_you_forgot
# render-deploy.sh --out 的定向测试。
#
# 这条命令是渲染产物的**唯一**入口：产物不进仓，读者（引导器构建、契约测试、部署
# 门、集群内落地端、回滚）在读的那一刻调它现场生成。所以它必须证明三件事：
#   1. 它真的写出了一整棵（每个 profile 都有清单），而且**一个字节都不改树**——
#      仓库里的渲染链是只读的，否则读者会互相踩，或者把「读过一次」变成一次提交；
#   2. 同样输入渲两遍字节相同——读者拿到的产物不随「谁先跑到」变；
#   3. 解析不了的产物直接拒绝写出（重复键、超 15 字符的端口名）。这两条在
#      `deploy/rendered` 还进仓时由新鲜度门顺带守着，现在写出点是唯一的守卫。
#
# 旧的 `--check`（重渲染后与已提交产物 diff）随产物一起退场：没有已提交的产物，
# 就没有「新鲜」这件事可言。这一个用例断言它真的不在了——留一个只判半边的开关，
# 下一个人会以为产物还在被比对。
#
# 每个用例都在真树 deploy/ 的一份副本上跑（脚本按自身位置算 REPO_ROOT）。
#
# 用法：bash deploy/scripts/tests/render-freshness.test.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
gate_rel="deploy/scripts/render-deploy.sh"
# 没有集群的渲染机：有状态副本数用夹具（A44 的实测输入），不是猜一个 1。
export COGNEVA_READY_SERVERS="${COGNEVA_READY_SERVERS:-3}"
# 副本树里没有 target/：渲染器二进制经 COGNEVA_BIN 指向真树的构建产物。
export COGNEVA_BIN="${COGNEVA_BIN:-$repo/target/debug/cogneva}"
export COGNEVA_KUBECTL="${COGNEVA_KUBECTL:-false}"
export COGNEVA_IMAGE="${COGNEVA_IMAGE:-localhost:30500/cogneva:local}"
[ -x "$COGNEVA_BIN" ] || {
  echo "缺少依赖：渲染器二进制 $COGNEVA_BIN（先 cargo build --bin cogneva）" >&2
  exit 2
}
fail() { echo "FAIL: $*" >&2; exit 1; }

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }
python3 -c 'import yaml' 2>/dev/null || {
  echo "缺少依赖：python3-yaml" >&2
  exit 2
}

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
# 基线是**真树的 deploy/**：门只读 deploy/assets 与 scripts。
case_dir() { # case_dir <名字> -> 打印一份可以随便改的树根
  local d="${work}/$1"
  mkdir -p "${d}"
  cp -a "${repo}/deploy" "${d}/deploy"
  printf '%s' "${d}"
}

tree_digest() { # tree_digest <树根> -> deploy/ 下每个文件的路径与内容摘要
  ( cd "$1" && find deploy -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | awk '{print $1}' )
}

render_out() { # render_out <树根> <输出目录> -> 合并输出，回传退出码
  local out
  if out="$(bash "$1/${gate_rel}" --out "$2" 2>&1)"; then
    printf '%s\n' "${out}"; return 0
  else
    printf '%s\n' "${out}"; return 1
  fi
}

# 在一份文档里按字面量改一处，锚点必须正好出现一次——锚点搬家后替换会变成空操作，
# 而空操作的用例是绿的（变异要先断言它生效了）。
edit_once() { # edit_once <文件> <旧串> <新串>
  python3 - "$@" <<'PY'
import sys
path, old, new = sys.argv[1:4]
text = open(path, encoding="utf-8").read()
n = text.count(old)
assert n == 1, f"{path}: 锚点 {old!r} 出现 {n} 次，要正好一次"
open(path, "w", encoding="utf-8").write(text.replace(old, new, 1))
PY
}

# 用例 1：真树副本渲出一整棵，且树一个字节都没变。
d="$(case_dir copy)"
before="$(tree_digest "${d}")"
if ! out="$(render_out "${d}" "${work}/out-1")"; then
  fail "真树副本渲染失败（基线先红了，后面的用例都不成立）：${out}"
fi
after="$(tree_digest "${d}")"
[ "${before}" = "${after}" ] \
  || fail "--out 改了树：渲染输入被写回仓，读者之间会互相踩（差在 deploy/ 下，逐文件比对）"
mapfile -t profiles < <("${COGNEVA_BIN}" render-manifests --list-profiles)
[ "${#profiles[@]}" -gt 0 ] || fail "渲染器一个 profile 都没有列出，这个用例没有题目"
for name in "${profiles[@]}"; do
  count="$(find "${work}/out-1/${name}" -maxdepth 1 -name '*.yaml' -type f 2>/dev/null | wc -l || true)"
  [ "${count}" -gt 0 ] || fail "${name} 渲染后一个清单都没有（空目录读作「本来就没有东西」）"
done

# 用例 2：同样输入渲两遍，字节相同。
if ! render_out "${d}" "${work}/out-2" >/dev/null; then
  fail "第二次渲染失败：${d}"
fi
diff -r "${work}/out-1" "${work}/out-2" >/dev/null \
  || fail "两次渲染的字节不同：读者拿到的产物随「谁先跑到」变"

# 用例 3：`--check` 不在了（产物不提交，没有可比的另一边）。
if out="$(bash "${d}/${gate_rel}" --check 2>&1)"; then
  fail "--check 还在且绿着：新鲜度门已经随产物退场，它不该继续存在：${out}"
fi
grep -q 'usage' <<<"${out}" || fail "拒绝 --check 时没说它是用法错：${out}"

# 用例 4：渲染器产出里写重了一个键 -> 拒绝写产物。
#
# 重复键的产物**能渲染出来也能提交上去**；它违反的是「产物能被解析」。真实故障：
# 一份 NetworkPolicy 的 metadata.labels 先由助手写了一边，模板里又手写了一遍，
# 渲染成功、文件写进了树，等到 API server 与部署器的清单读取器解析时才被整份
# 拒绝。写出点自己先把每份文档解析一遍——现在这是唯一的守卫。用假渲染器把
# 带重复键的流喂进来，证明这道守卫还在。
fake_renderer() { # fake_renderer <目录> <YAML 正文> -> 打印假渲染器路径
  local dir="$1" body="$2"
  mkdir -p "$dir"
  {
    printf '#!/bin/sh\n'
    printf 'if [ "$1" = render-manifests ] && [ "$2" = --list-profiles ]; then\n'
    printf '  printf "k3s-single\\nk3s-multi\\nk8s-standard\\n"; exit 0\n'
    printf 'fi\n'
    printf 'cat <<'"'"'YAML'"'"'\n'
    printf '%s\n' "$body"
    printf 'YAML\n'
  } > "$dir/cogneva"
  chmod +x "$dir/cogneva"
  printf '%s' "$dir/cogneva"
}

dup_body='apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva-test
  namespace: cogneva
  labels:
    app.kubernetes.io/name: cogneva
    app.kubernetes.io/name: duplicate
spec:
  replicas: 1
  selector:
    matchLabels:
      app: test
  template:
    metadata:
      labels:
        app: test
    spec:
      containers:
        - name: c
          image: x
          resources:
            requests: {cpu: 10m, memory: 16Mi}
            limits: {cpu: 100m, memory: 128Mi}'
d="$(case_dir duplicate-key)"
fake="$(fake_renderer "${work}/fake-dup" "${dup_body}")"
if out="$(COGNEVA_BIN="${fake}" bash "${d}/${gate_rel}" --out "${work}/out-dup" 2>&1)"; then
  fail "渲染产出里写重了键，渲染仍然写出了产物（解析不了的清单会一直被提交）：${out}"
fi
grep -q "duplicate key 'app.kubernetes.io/name'" <<<"${out}" \
  || fail "红了，但没报出重复的那个键：${out}"

# 用例 5：容器端口名超过 15 字符 -> 拒绝写产物。
#
# `postgres-metrics` 有 16 个字符，yaml 层面完全合法，CI 也全绿，直到部署器把这批
# 清单 apply 上去时整份 StatefulSet 被拒——落地通道为此停了 12 小时。
port_body='apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva-test
  namespace: cogneva
spec:
  replicas: 1
  selector:
    matchLabels:
      app: test
  template:
    metadata:
      labels:
        app: test
    spec:
      containers:
        - name: c
          image: x
          ports:
            - name: postgres-metrics
              containerPort: 9090
          resources:
            requests: {cpu: 10m, memory: 16Mi}
            limits: {cpu: 100m, memory: 128Mi}'
d="$(case_dir long-port-name)"
fake="$(fake_renderer "${work}/fake-port" "${port_body}")"
if out="$(COGNEVA_BIN="${fake}" bash "${d}/${gate_rel}" --out "${work}/out-port" 2>&1)"; then
  fail "端口名超过 15 字符，渲染仍然写出了产物（apply 会整份拒掉）：${out}"
fi
grep -q "超过 15 的上限" <<<"${out}" \
  || fail "红了，但没报出超长的是哪个端口：${out}"

# 用例 6：产物少了一份文件、`.stamp` 还在 -> `--ensure` 重渲，而不是判它新鲜。
#
# 真实故障（2026-11-28）：一次被杀掉的渲染留下 `.stamp` 与两个文件，`--ensure`
# 只判了「profile 目录非空」，于是判它新鲜，读者在缺掉的那份 ConfigMap 上读到
# No such file。完整性按渲染器自己写出的 `.manifest` 逐条判。
d="$(case_dir damaged)"
ensure() { bash "${d}/deploy/scripts/lib/rendered-cache.sh" --ensure "${d}" >/dev/null 2>&1; }
ensure || fail "副本的渲染产物都生成不出来，这个用例没有题目"
[ -f "${d}/deploy/rendered/.manifest" ] || fail "--ensure 写出了产物却没记下它写的是哪些文件"
victim="$(find "${d}/deploy/rendered/k3s-single" -maxdepth 1 -name '*.yaml' -type f | LC_ALL=C sort | head -1)"
[ -n "${victim}" ] || fail "k3s-single 里一个文件都没有，这个用例没有题目"
rm -f "${victim}"
ensure || fail "产物少一份之后 --ensure 失败"
[ -f "${victim}" ] \
  || fail "少了一份产物而 .stamp 还在，--ensure 仍判它新鲜（缺的文件不会回来）"

# 用例 7：清单本身丢了 -> 无从判完整，只能重渲。
rm -f "${d}/deploy/rendered/.manifest"
ensure || fail "清单丢失之后 --ensure 失败"
[ -f "${d}/deploy/rendered/.manifest" ] \
  || fail "清单丢了而 --ensure 没重渲（没有清单就判不了完整，不该沿用）"

# 用例 8：交付输入从这里进渲染器——COGNEVA_IMAGE 传到产物，固定数据从
# deploy/assets 读（改资产，产物跟着变）。
d="$(case_dir switch-inputs)"
python3 - "${d}/deploy/assets/evolution-config-single.json" <<'PY'
import sys
path = sys.argv[1]
text = open(path, encoding="utf-8").read()
old, new = '"CARGO_BUILD_JOBS": "3"', '"CARGO_BUILD_JOBS": "9"'
assert text.count(old) == 1, f"{path}: anchor {old!r} not unique"
open(path, "w", encoding="utf-8").write(text.replace(old, new, 1))
PY
custom="registry.example.invalid/cogneva:switch-test"
out_img="${work}/out-switch"
if ! COGNEVA_IMAGE="${custom}" bash "${d}/${gate_rel}" --out "${out_img}" >/dev/null 2>&1; then
  fail "带 COGNEVA_IMAGE 与改动资产的渲染失败"
fi
python3 - "${out_img}/k3s-single" "${custom}" <<'PY' || fail "渲染器输入没有从 env / deploy/assets 进产物"
import glob, os, sys, yaml

directory, image = sys.argv[1], sys.argv[2]
docs = []
for path in sorted(glob.glob(os.path.join(directory, "*.yaml"))):
    docs.extend(d for d in yaml.safe_load_all(open(path)) if d)


def find(kind, name):
    for doc in docs:
        if doc.get("kind") == kind and (doc.get("metadata") or {}).get("name") == name:
            return doc
    raise SystemExit(f"missing {kind}/{name}")


evolution_config = find("ConfigMap", "cogneva-evolution-config")["data"]
if evolution_config.get("CARGO_BUILD_JOBS") != "9":
    raise SystemExit(
        f"deploy/assets change did not reach the ConfigMap: {evolution_config.get('CARGO_BUILD_JOBS')!r}"
    )
gateway = find("Deployment", "cogneva")
image_in_manifest = gateway["spec"]["template"]["spec"]["containers"][0]["image"]
if image_in_manifest != image:
    raise SystemExit(f"COGNEVA_IMAGE did not reach the Deployment: {image_in_manifest!r}")
evolution = find("Deployment", "cogneva-evolution")
pod = evolution["spec"]["template"]["spec"]
for container in pod.get("containers", []) + pod.get("initContainers", []):
    if container.get("name") in ("cogneva", "seed-source"):
        if container.get("image") != image:
            raise SystemExit(
                f"COGNEVA_IMAGE did not reach evolution/{container.get('name')}: {container.get('image')!r}"
            )
PY

echo "OK: --out 写出每个 profile 的整棵、不改树、两次渲染字节相同；--check 已退场；渲染产出写重键与超长端口名时渲染拒绝写出；产物缺件或清单丢失时 --ensure 重渲；COGNEVA_IMAGE 与 deploy/assets 进渲染器"
