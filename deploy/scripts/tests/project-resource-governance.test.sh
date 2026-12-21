#!/usr/bin/env bash
# lane: static
# project-resource-governance.py 的分档：`--check` 要比过至少一份投影产物才算判过，
# 以及拓扑（节点数）从哪儿来——live cluster / 生成文件首部 / 显式参数，缺了就退 2，
# 不猜一个 1。
#
# 这条门原来只有两种结局：漂移（退 1）和 OK。`--check` 单独跑时要比对的表是空的，
# 循环一次也不进，drift 自然是空的，于是它印的正是「两份投影都与渲染集一致」——
# 零份文件与全部一致在输出上同形。第三种结局（退 3，没判成）就是这次补的那一格。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
bash "${repo}/deploy/scripts/lib/rendered-cache.sh" --ensure "${repo}" >/dev/null 2>&1 || true
gate="${here}/../project-resource-governance.py"
fail() { echo "FAIL: $*"; exit 1; }

[ -f "${gate}" ] || fail "gate not found: ${gate}"

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

rendered="${repo}/deploy/rendered/k3s-single"
# CI 没有集群：`--check` 按产物首部记下的拓扑重算。这份文件就是那份产物。
recorded="${repo}/deploy/observability/governance/values.resource-governance.k3s-single.yaml"
# CI 没有集群：容量律的分子按夹具给（全集群 allocatable 之和），分母由渲染集现算。
# 盘也一样：总量取 Ready 节点 ephemeral-storage 之和，单台最大值取最大的一台。
capacity_args=(--capacity-cpu-milli 72000 --capacity-memory-bytes 399431958528 \
    --capacity-storage-bytes 600000000000 --capacity-storage-max-bytes 200000000000)
for f in "${rendered}" "${recorded}"; do
    [ -e "${f}" ] || fail "缺输入：${f}"
done

run() { # <期望退出码> <输出里必须出现的串> <额外参数...>
    local want="$1" needle="$2" out rc=0
    shift 2
    out="$(python3 "${gate}" --rendered "${rendered}" \
        --nodes-from "${recorded}" "${capacity_args[@]}" \
        --largest-limit-from "${recorded}" "$@" 2>&1)" || rc=$?
    if [ "${rc}" -ne "${want}" ]; then
        printf '%s\n' "${out}" >&2
        fail "exit ${rc}，期望 ${want}（参数：$*）"
    fi
    if [ -n "${needle}" ]; then
        case "${out}" in
            *"${needle}"*) ;;
            *) printf '%s\n' "${out}" >&2; fail "输出里没有「${needle}」" ;;
        esac
    fi
}

# --- 零份比对：什么都不判的时候不许印「一致」。
run 3 '没有可比对的投影产物' --check

# --- 一份比对：写出来再核对，必须绿，且绿的那句说清比过了。
run 0 '' --write-values "${work}/values.yaml" --quiet
run 0 '额度与渲染集一致' --write-values "${work}/values.yaml" --check

# --- 漂移仍然要红：产物被人手改过。
printf '# hand edit\n' >>"${work}/values.yaml"
run 1 '与投影不一致' --write-values "${work}/values.yaml" --check

# --- 余量必须把稳态占比压在上游告警阈值之下。
# 这个额度的稳态 used 就是 PVC 声明和本身（准入按声明记，声明多少就占多少），所以
# used/hard 只有余量一个变量。kube-prometheus-stack 自带的 KubeQuotaAlmostFull 在
# 过 0.9 时报警：余量 1.1 落在 0.909，那盏灯从装机那一刻起就是红的（2026-10-30 现网
# 实测 requests.storage 391/430＝90.9%）。判据只有一条——额度对声明和的比值必须
# 严格大于 1/0.9；两个数都从这一段自己印的读数里取，不在这里重算渲染集。
projection="$(python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${recorded}" "${capacity_args[@]}" 2>&1)"
hard="$(sed -n 's/.*storage \([0-9]\+\)Gi（声明和 .*/\1/p' <<<"${projection}")"
declared="$(sed -n 's/.*声明和 \([0-9.]\+\)GiB.*/\1/p' <<<"${projection}")"
if [ -z "${hard}" ] || [ -z "${declared}" ]; then
    printf '%s\n' "${projection}" >&2
    fail "读数里没有「storage X Gi（声明和 Y GiB）」——这个余量判不了"
fi
if ! awk -v h="${hard}" -v d="${declared}" \
    'BEGIN { exit !(h > d && h / d > 1 / 0.9) }'; then
    fail "存储余量不足：${hard}Gi 对声明和 ${declared}GiB，稳态占比高于 0.9"
fi

# --- 读数面：写出来的文件必须带着额度，而不是零额度的一份。
case "$(cat "${work}/values.yaml")" in
    *limitsCpu*) ;;
    *) fail "投影产物里没有 limitsCpu —— 空投影会写出零额度" ;;
esac

# --- 拓扑：节点数从 live cluster 读、记进产物首部，--check 再按它重算。
# 三条来源按 --nodes > --nodes-from > COGNEVA_NODES > live 的顺序解析；哪一条都没有
# 时退 2，不猜一个 1——猜 1 与真只有 1 个节点在产物上完全同形。
cat >"${work}/kubectl-three" <<'SH'
#!/usr/bin/env bash
# 假 kubectl：`get nodes` 答拓扑；`get deploy,sts` 答活工作负载的最大单容器声明
# （高于 chart 的声明），与真实集群上自适应循环抬到的那一格同形。
case "$*" in
  *"get deploy,sts"*)
    printf '{"items":[{"metadata":{"name":"cogneva"},"spec":{"template":{"spec":{"containers":[{"name":"cogneva","resources":{"requests":{"cpu":"230m","memory":"1104Mi"},"limits":{"cpu":"8","memory":"16Gi"}}}]}}}}]}\n'
    ;;
  *)
    printf '{"items":[{"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"24","memory":"124Gi","ephemeral-storage":"100Gi"}}},{"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"24","memory":"124Gi","ephemeral-storage":"100Gi"}}},{"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"24","memory":"124Gi","ephemeral-storage":"100Gi"}}}]}\n'
    ;;
esac
SH
chmod +x "${work}/kubectl-three"

# live cluster 说 3 个节点 → 产物首部记 3，并且这一跑的数值与显式 --nodes 3 逐字节相同
# （说明它真的把 3 用进了算式，而不是只记在首部）。
COGNEVA_KUBECTL="${work}/kubectl-three" python3 "${gate}" \
    --rendered "${rendered}" \
    --write-values "${work}/live-nodes.yaml" --quiet
grep -qx '# topology-nodes: 3' "${work}/live-nodes.yaml" \
    || fail "投影产物没有记下 live cluster 的拓扑（首部没有 '# topology-nodes: 3'）"
python3 "${gate}" --rendered "${rendered}" \
    --nodes 3 "${capacity_args[@]}" \
    --capacity-storage-bytes $((3 * 100 * 1024 ** 3)) \
    --capacity-storage-max-bytes $((100 * 1024 ** 3)) \
    --largest-limit-cpu-milli 8000 --largest-limit-memory-bytes 17179869184 \
    --largest-limit-from "${work}/live-nodes.yaml" \
    --write-values "${work}/explicit-3.yaml" --quiet
# 首部的 `largest-limit-source` 是有意记录「量到的」与「给的」之别，两跑必然
# 一个 live 一个 explicit；除这一行外其余字节必须相同，才说明节点数真的进了算式。
diff -q <(grep -v '^# largest-limit-source:' "${work}/live-nodes.yaml") \
    <(grep -v '^# largest-limit-source:' "${work}/explicit-3.yaml") >/dev/null \
    || fail "从 live cluster 读到的 3 与显式 --nodes 3 投影出的不是同一份：节点数没有进算式"

# 活读数进产物：每工作负载第一容器的 requests/limits 是模板发 resources 的来源，
# 不是 values 里的常量。换读数要跟着变——这是那条「换输入 ⇒ 值跟着变」的证明。
grep -q '^    cogneva:$' "${work}/live-nodes.yaml" \
    || fail "产物里没有 cogneva 的活读数块：$(grep -n 'workloads:' "${work}/live-nodes.yaml")"
grep -q 'limits: {cpu: "8", memory: "16Gi"}' "${work}/live-nodes.yaml" \
    || fail "活读数块没有记下 live 的 8/16Gi：$(grep -A2 'cogneva:' "${work}/live-nodes.yaml")"

# 拓扑变了，额度必须跟着变（DaemonSet 逐节点铺开）。
python3 "${gate}" --rendered "${rendered}" \
    --nodes 1 "${capacity_args[@]}" \
    --largest-limit-cpu-milli 8000 --largest-limit-memory-bytes 17179869184 \
    --write-values "${work}/explicit-1.yaml" --quiet
if cmp -s "${work}/explicit-1.yaml" "${work}/explicit-3.yaml"; then
    fail "3 节点的投影与 1 节点的逐字节相同：节点数没有进额度（DaemonSet 的副本数）"
fi

# --check 按产物首部重算：拿 3 节点那份核对自己必须绿；拿它按 1 节点重算必须红。
python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${work}/explicit-3.yaml" --capacity-from "${work}/explicit-3.yaml" \
    --largest-limit-from "${work}/explicit-3.yaml" \
    --write-values "${work}/explicit-3.yaml" --check --quiet \
    || fail "--check 没有按生成文件首部的拓扑重算（3 节点核对 3 节点失败）"
if python3 "${gate}" --rendered "${rendered}" \
    --nodes 1 "${capacity_args[@]}" --largest-limit-from "${work}/explicit-3.yaml" \
    --write-values "${work}/explicit-3.yaml" --check --quiet 2>/dev/null; then
    fail "按 1 节点重算与 3 节点的产物一致：核对没有读拓扑"
fi

# 首部没有记录的文件不能拿来核对：那是在按一个不知道的拓扑重算。
printf 'resourceGovernance:\n  quota:\n    limitsCpu: "1"\n' >"${work}/no-topology.yaml"
out=$(COGNEVA_KUBECTL=/bin/false python3 "${gate}" \
    --rendered "${rendered}" \
    --nodes-from "${work}/no-topology.yaml" 2>&1) && rc=0 || rc=$?
[ "${rc}" -eq 2 ] || fail "首部没有拓扑时期望退 2，实得 ${rc}（${out}）"
case "${out}" in
    *topology-nodes*) ;;
    *) fail "首部没有拓扑时没说缺的是什么：${out}" ;;
esac

# 一条来源都没有（无集群、无 --nodes、无 --nodes-from、无 COGNEVA_NODES）→ 退 2，不猜 1。
out=$(COGNEVA_KUBECTL=/bin/false python3 "${gate}" \
    --rendered "${rendered}" 2>&1) && rc=0 || rc=$?
[ "${rc}" -eq 2 ] || fail "拓扑一问三不知时期望退 2，实得 ${rc}（${out}）"
case "${out}" in
    *'不猜一个 1'*) ;;
    *) fail "拓扑问不到时没有说清「不猜 1」：${out}" ;;
esac


# --- 活声明上限：LimitRange max 必须 ≥ 活工作负载声明的最大单容器 limits，
# 换读数就跟着变。只按渲染集算（app/evolution 在 chart 里没有 limits）会得到一个低于活声明的上限，
# 而活对象被自适应循环抬到渲染集之上——下一次重建就被准入拒掉。这一格钉两件事：
# 读数进算式，以及产物首部记下读数供离线重算。
python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${recorded}" "${capacity_args[@]}" \
    --largest-limit-cpu-milli 10000 --largest-limit-memory-bytes 21474836480 \
    --write-values "${work}/largest-10.yaml" --quiet
grep -qx '    maxCpu: "10"' "${work}/largest-10.yaml" \
    || fail "活声明 10000m 时投影 maxCpu 不是 10：$(grep maxCpu "${work}/largest-10.yaml")"
grep -qx '    maxMemory: 20Gi' "${work}/largest-10.yaml" \
    || fail "活声明 20Gi 时投影 maxMemory 不是 20Gi：$(grep maxMemory "${work}/largest-10.yaml")"
grep -qx '# largest-limit-cpu-milli: 10000' "${work}/largest-10.yaml" \
    || fail "产物首部没有记下活声明读数（离线 --check 没法重算）"
python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${recorded}" "${capacity_args[@]}" \
    --largest-limit-cpu-milli 12000 --largest-limit-memory-bytes 25769803776 \
    --write-values "${work}/largest-12.yaml" --quiet
grep -qx '    maxCpu: "12"' "${work}/largest-12.yaml" \
    || fail "读数换成 12000m 后投影 maxCpu 没跟着变：$(grep maxCpu "${work}/largest-12.yaml")"
grep -qx '    maxMemory: 24Gi' "${work}/largest-12.yaml" \
    || fail "读数换成 24Gi 后投影 maxMemory 没跟着变：$(grep maxMemory "${work}/largest-12.yaml")"
if cmp -s "${work}/largest-10.yaml" "${work}/largest-12.yaml"; then
    fail "两次读数不同而产物逐字节相同：活声明没有进算式"
fi
# 首部里记的读数小于活声明时，按首部重算的产物必须与它不一致（红）。
if python3 "${gate}" --rendered "${rendered}" \
    --nodes 6 --capacity-from "${recorded}" \
    --largest-limit-cpu-milli 12000 --largest-limit-memory-bytes 25769803776 \
    --write-values "${work}/largest-10.yaml" --check --quiet 2>/dev/null; then
    fail "首部读数 10000m 时核对 12000m 的产物仍是绿的：核对没有读活声明读数"
fi


# --- 写回路径：目标文件首部是旧读数（低于活声明），live 给的是更高的活声明。
# 产物必须记 live 的 10000/20 且天花板 10/20——首部与天花板同源；随后按这份文件
# 自己 --check 必须绿（若只换首部不换天花板，这里会红）。
cat >"${work}/writeback.yaml" <<'YAML'
# GENERATED by deploy/scripts/project-resource-governance.py — DO NOT EDIT.
# topology-nodes: 6
# ↑ 节点数取自渲染时连着的那个集群。
# capacity-cpu-milli: 72000
# capacity-memory-bytes: 399431958528
# capacity-slots: 60
# ↑ 容量律的输入。
# largest-limit-cpu-milli: 4000
# largest-limit-memory-bytes: 12884901888
# largest-limit-source: live
# ↑ 活工作负载的最大单容器 limits。
YAML
cat >"${work}/kubectl-live" <<'SH'
#!/usr/bin/env bash
# 假 kubectl：只答 `get deploy,sts,ds,cronjob,job`，给一份高于首部的活声明。
printf '{"items":[{"spec":{"template":{"spec":{"containers":[{"name":"cogneva","resources":{"limits":{"cpu":"10","memory":"20Gi"}}}]}}}}]}\n'
SH
chmod +x "${work}/kubectl-live"
COGNEVA_KUBECTL="${work}/kubectl-live" python3 "${gate}" \
    --rendered "${rendered}" \
    --nodes-from "${work}/writeback.yaml" --capacity-from "${work}/writeback.yaml" \
    --write-values "${work}/writeback.yaml" --quiet
grep -qx '# largest-limit-cpu-milli: 10000' "${work}/writeback.yaml" \
    || fail "写回没有把 live 读数记进首部：$(grep 'largest-limit-cpu' "${work}/writeback.yaml")"
grep -qx '    maxCpu: "10"' "${work}/writeback.yaml" \
    || fail "写回的天花板没有按 live 读数算：$(grep maxCpu "${work}/writeback.yaml")"
python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${work}/writeback.yaml" --capacity-from "${work}/writeback.yaml" \
    --largest-limit-from "${work}/writeback.yaml" \
    --write-values "${work}/writeback.yaml" --check --quiet \
    || fail "写回产物按自己的首部核对不是绿的（首部与天花板不同源）"

echo "project-resource-governance.test: all checks passed"

# --- 没声明资源的容器按准入会给它填的默认值算。
#
# 投影按 0 算的那一版，额度会比准入实际记的小，差额恰好是默认层；下一次滚动时
# 准入先拒掉新 Pod，现场读作「这一版永远滚不上去」（2026-11-24 实撞：namespace
# 的 requests.cpu 硬上限 5、已用 2.66，而库的模板要 3.04，Pod 一直建不出来）。
probe="${work}/probe"
mkdir -p "${probe}"
cat >"${probe}/plain.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: probe}
spec:
  replicas: 2
  template:
    spec:
      containers:
        - name: c
          image: busybox
YAML
cat >"${probe}/with-defaults.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: probe}
spec:
  replicas: 2
  template:
    spec:
      containers:
        - name: c
          image: busybox
---
apiVersion: v1
kind: LimitRange
metadata: {name: cogneva-limits}
spec:
  limits:
    - type: Container
      default: {cpu: 750m, memory: 256Mi}
      defaultRequest: {cpu: 500m, memory: 128Mi}
YAML
requests_of() { # <rendered 文件>
    python3 "${gate}" --rendered "$1" --nodes 1 "${capacity_args[@]}" \
        --write-values "${work}/probe/out.yaml" --quiet 2>/dev/null
    awk -F'"' '/requestsCpu:/ {print $2; exit}' "${work}/probe/out.yaml"
}
plain="$(requests_of "${probe}/plain.yaml")"
with_defaults="$(requests_of "${probe}/with-defaults.yaml")"
if [ "${plain}" = "0" ] && [ "${with_defaults}" = "2" ]; then
    echo "ok    - 未声明的容器按准入默认值计（0 → 2 核）"
else
    printf 'FAIL: 未声明的容器没有按准入默认值计：无默认 %s，有默认 %s\n' "${plain}" "${with_defaults}" >&2
    exit 1
fi

# --- 连接上限的推导：实测并发决定每池目标，换输入值跟着变。
python3 - "$gate" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("prg", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)
# 峰值触到池上限：读数只说「至少这么多」，下一档是上限 +1；6 进程 × 5 池 × 7 + 3 个保留。
assert m.postgres_max_connections(6, 6, 6, 5) == 213, m.postgres_max_connections(6, 6, 6, 5)
# 没用满：按实测 3 的 120% 向上取整到 4；同一套拓扑。
assert m.postgres_max_connections(3, 6, 6, 5) == 123, m.postgres_max_connections(3, 6, 6, 5)
# 换输入（进程数）⇒ 值跟着变。
assert m.postgres_max_connections(6, 6, 7, 5) != m.postgres_max_connections(6, 6, 6, 5)
PY
echo "ok   postgres connection ceiling follows its measured inputs"

# --- 最坏同时滚动：两个 Deployment 的 surge 同时计入，不是取最大的一份 ---
python3 - "$gate" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("prg", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

def deployment(name, mem):
    return {
        "kind": "Deployment",
        "metadata": {"name": name},
        "spec": {
            "replicas": 1,
            "strategy": {"type": "RollingUpdate", "rollingUpdate": {"maxSurge": 1}},
            "template": {"spec": {"containers": [{
                "name": "c",
                "resources": {
                    "requests": {"cpu": "100m", "memory": mem},
                    "limits": {"cpu": "1", "memory": mem},
                },
            }]}},
        },
    }

p = m.project([deployment("a", "1Gi"), deployment("b", "1Gi")], 1,
              default_cpu="100m", default_memory="64Mi", pvc_min="1Gi")
gib = 1024 ** 3
assert p["_detail"]["overlap_mem"] == 2 * gib, p["_detail"]["overlap_mem"]
assert p["_detail"]["overlap_cpu"] == 2.0, p["_detail"]["overlap_cpu"]
assert p["pods"] == "4", p["pods"]
PY
echo "ok   worst-case simultaneous roll counts every deployment's surge"

# --- 容量律：默认 request=limit=allocatable÷共存槽位；换容量或槽位，值跟着变 ---
python3 - "$gate" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("prg", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

def pod(name, containers):
    return {
        "kind": "Deployment",
        "metadata": {"name": name},
        "spec": {
            "replicas": 1,
            "strategy": {"type": "Recreate"},
            "template": {"spec": {"containers": [
                {"name": f"c{i}", "image": "cogneva:x"} for i in range(containers)
            ]}},
        },
    }

docs = [pod("a", 2), pod("b", 2)]           # 4 个槽位
cpu, mem = m.capacity_defaults(24000, 8 * 1024 ** 3, m.pod_slots(docs, 1))
assert (cpu, mem) == ("6000m", "2048Mi"), (cpu, mem)

# 换输入（容量翻倍）⇒ 值跟着变。
cpu2, mem2 = m.capacity_defaults(48000, 16 * 1024 ** 3, m.pod_slots(docs, 1))
assert (cpu2, mem2) == ("12000m", "4096Mi"), (cpu2, mem2)

# 换输入（再加两份容器）⇒ 值跟着变小。
cpu3, mem3 = m.capacity_defaults(24000, 8 * 1024 ** 3, m.pod_slots(docs + [pod("c", 4)], 1))
assert (cpu3, mem3) == ("3000m", "1024Mi"), (cpu3, mem3)

# 分子等不到：拒绝，不给默认值。
try:
    m.capacity_defaults(0, 0, 0)
except SystemExit:
    pass
else:
    raise AssertionError("槽位为 0 时应拒绝渲染")
PY
echo "ok   the capacity law divides allocatable by co-resident slots"
# --- 副本律：标了 topology 或 hpa 的 Deployment 在 N 节点上的结构下限都是
# min(N,2)。这份夹具的渲染声明是 1 副；4 节点的额度必须明显高于 1 节点的额度，
# 否则第二副的 requests 没有位置（滚动时准入会以 requests.memory 拒绝）。
# hpa 的 maxReplicas 由实测峰值派生、没有静态上限；投影至少要为结构下限留位。
for law in topology hpa; do
    cat > "${work}/replica-law-${law}.yaml" <<YAML
apiVersion: apps/v1
kind: Deployment
metadata:
  name: gateway
  annotations:
    cogneva.io/replica-policy: ${law}
spec:
  replicas: 1
  template:
    spec:
      containers:
        - name: c
          resources:
            requests: {cpu: 100m, memory: 1Gi}
            limits: {cpu: 1, memory: 2Gi}
YAML
    mem_at() { # <nodes>
        python3 "${gate}" --rendered "${work}/replica-law-${law}.yaml" \
            --nodes "$1" "${capacity_args[@]}" \
            --write-values "${work}/law-${law}-$1.yaml" --quiet 2>/dev/null
        awk '/requestsMemory:/ {print $2; exit}' "${work}/law-${law}-$1.yaml"
    }
    mem_one="$(mem_at 1)"
    mem_four="$(mem_at 4)"
    if [ "${mem_one}" = "2Gi" ] && [ "${mem_four}" = "3Gi" ]; then
        echo "ok    - ${law} 副本律进了投影（1 节点 ${mem_one} → 4 节点 ${mem_four}）"
    else
        printf 'FAIL: %s 副本律没有进投影：1 节点 %s，4 节点 %s（期望 2Gi / 3Gi）\n' \
            "${law}" "${mem_one}" "${mem_four}" >&2
        exit 1
    fi
done

# --- 部署器判据 Job：部署面不写那四个 env 时，按准入默认值计，不是按 0 计 ---
# 它由代码在运行期建，渲染集里只有 configmap 里那四个覆盖值。四个都不写是
# 现在的形态（默认值由容量律给）：按 0 算的额度刚好放不下这个 Job 自己的
# 默认层，滚动时准入会拒掉它，理由却写在别的维度上。
python3 - "$gate" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("prg", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

def cm(data):
    return {"kind": "ConfigMap", "metadata": {"name": "cogneva-evolution-config"}, "data": data}

defaults = (0.5, 512 * 1024 ** 2, 2.0, 2 * 1024 ** 3)
absent = m.deployer_job_size([cm({})], defaults)
assert absent == {"limits_cpu": 2.0, "limits_mem": 2 * 1024 ** 3,
                  "requests_cpu": 0.5, "requests_mem": 512 * 1024 ** 2}, absent
written = m.deployer_job_size([cm({
    "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_REQUEST": "200m",
    "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_REQUEST": "64Mi",
    "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT": "2",
    "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_LIMIT": "512Mi",
})], defaults)
assert written["requests_cpu"] == 0.2 and written["limits_mem"] == 512 * 1024 ** 2, written
PY
echo "ok   the deployer job's undeclared dimensions come from the admission defaults"

# --- raw 渲染输入（治理层关闭，没有 LimitRange）：未声明维度的容器要按本轮
# 容量律导出的准入默认值计。按 0 计的那一版与最终渲染的 ResourceQuota 差出
# 整条默认层：渲染产物写 56 核，投影却写 41 核，两个数谁都不是真值。
cat > "${work}/undeclared.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: undeclared
spec:
  replicas: 1
  strategy:
    type: Recreate
  template:
    spec:
      containers:
        - name: c
          image: x
YAML
admission_args=(--rendered "${work}/undeclared.yaml" --nodes 1 \
    --capacity-cpu-milli 1000 --capacity-memory-bytes 1073741824 \
    --default-cpu 1 --default-memory 1Gi \
    --default-request-cpu 100m --default-request-memory 256Mi \
    --largest-limit-cpu-milli 1000 --largest-limit-memory-bytes 1073741824)
python3 "${gate}" "${admission_args[@]}" \
    --write-values "${work}/undeclared-off.yaml" --quiet
python3 "${gate}" "${admission_args[@]}" --admission-defaults \
    --write-values "${work}/undeclared-on.yaml" --quiet
grep -q 'limitsCpu: "0"' "${work}/undeclared-off.yaml" \
    || fail "没有 LimitRange 且未声明 --admission-defaults 时，未声明容器应按 0 计"
grep -q 'limitsCpu: "2"' "${work}/undeclared-on.yaml" \
    || fail "raw 输入的未声明容器没有按容量律导出的准入默认值计（应为容器的 1 核 + 判据 Job 的 1 核）：$(grep limitsCpu "${work}/undeclared-on.yaml")"
grep -q 'requestsCpu: "1"' "${work}/undeclared-on.yaml" \
    || fail "raw 输入的 requests 未声明维度没有按默认请求值计：$(grep requestsCpu "${work}/undeclared-on.yaml")"
grep -q 'limitsMemory: 2Gi' "${work}/undeclared-on.yaml" \
    || fail "raw 输入的 limits.memory 未声明维度没有按默认值计：$(grep limitsMemory "${work}/undeclared-on.yaml")"
echo "ok   raw render input charges the capacity-law admission defaults to undeclared containers"

# --- 存储律：声明缺席按准入的 PVC 默认值计；额度与单卷上限按节点的盘算 ---
python3 - "$gate" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("prg", sys.argv[1])
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

def workload():
    return {"kind": "Deployment", "metadata": {"name": "a"}, "spec": {
        "replicas": 1, "strategy": {"type": "Recreate"},
        "template": {"spec": {"volumes": [{"name": "v", "persistentVolumeClaim": {"claimName": "pvc-a"}}],
                              "containers": [{"name": "c", "image": "x"}]}}}}

def claim():
    return {"kind": "PersistentVolumeClaim", "metadata": {"name": "pvc-a"},
            "spec": {"accessModes": ["ReadWriteOnce"]}}

gib = 1024 ** 3
p = m.project([workload(), claim()], 1, pvc_min="1Gi",
              storage_capacity=(600 * 10 ** 9, 200 * 10 ** 9))
# 没写请求的 PVC：按 LimitRange 的默认值（= 回路量化格）计，不是按 0。
assert p["_detail"]["storage"] == gib, p["_detail"]["storage"]
assert p["requestsStorage"] == f"{-(-600 * 10**9 // gib)}Gi", p["requestsStorage"]
assert p["pvcMaxStorage"] == f"{-(-200 * 10**9 // gib)}Gi", p["pvcMaxStorage"]

# 量不到盘：额度退回「声明和 × 余量」，仍然非零（默认值已经把那一份算进去）。
p2 = m.project([workload(), claim()], 1, pvc_min="1Gi", storage_capacity=None)
assert p2["requestsStorage"] != "0Gi", p2["requestsStorage"]

# 换输入（盘更大）⇒ 额度跟着变。
p3 = m.project([workload(), claim()], 1, pvc_min="1Gi",
               storage_capacity=(1200 * 10 ** 9, 200 * 10 ** 9))
assert p3["requestsStorage"] != p["requestsStorage"], (p3["requestsStorage"], p["requestsStorage"])
PY
echo "ok   the storage quota follows the nodes' disks and the claim default"

# --- renderer env：投影把 LimitRange 的输入打成可 eval 的 COGNEVA_* 行 ---
env_out="$(python3 "${gate}" --rendered "${rendered}" \
    --nodes-from "${recorded}" --capacity-from "${recorded}" \
    --largest-limit-from "${recorded}" --render-env 2>/dev/null)"
eval "${env_out}"
[ "${COGNEVA_MIN_CPU}" = "10m" ] || { echo "FAIL: render-env min cpu=${COGNEVA_MIN_CPU}" >&2; exit 1; }
[ "${COGNEVA_MIN_MEMORY}" = "16Mi" ] || { echo "FAIL: render-env min memory=${COGNEVA_MIN_MEMORY}" >&2; exit 1; }
[ "${COGNEVA_PVC_MIN_STORAGE}" = "1Gi" ] || { echo "FAIL: render-env pvc min=${COGNEVA_PVC_MIN_STORAGE}" >&2; exit 1; }
[ -n "${COGNEVA_DEFAULT_CPU}" ] || { echo "FAIL: render-env default cpu missing" >&2; exit 1; }
echo "ok   render-env prints the LimitRange inputs the renderer consumes"

# --- 拓扑与盘也从 render-env 交给渲染器（同一次投影的读数） ---
header_nodes="$(awk '/^# topology-nodes:/{print $3; exit}' "${recorded}")"
header_storage="$(awk '/^# capacity-storage-bytes:/{print $3; exit}' "${recorded}")"
[ -n "${header_nodes}" ] || { echo "FAIL: recorded header has no topology-nodes" >&2; exit 1; }
[ -n "${header_storage}" ] || { echo "FAIL: recorded header has no capacity-storage-bytes" >&2; exit 1; }
[ "${COGNEVA_TOTAL_NODES}" = "${header_nodes}" ] \
  || { echo "FAIL: render-env nodes=${COGNEVA_TOTAL_NODES}, header=${header_nodes}" >&2; exit 1; }
[ "${COGNEVA_CLUSTER_DISK_CAPACITY_BYTES}" = "${header_storage}" ] \
  || { echo "FAIL: render-env disk=${COGNEVA_CLUSTER_DISK_CAPACITY_BYTES}, header=${header_storage}" >&2; exit 1; }
echo "ok   render-env carries the topology and disk readings the renderer consumes"

# --- workload-resources-json：活集群优先，读不到按记录快照，两处都没有就拒绝 ---
live_json="${work}/live-workloads.json"
cat > "${live_json}" <<'JSON'
{"items":[{"kind":"Deployment","metadata":{"name":"cogneva"},"spec":{"template":{"spec":{"containers":[{"name":"cogneva","startupProbe":{"failureThreshold":7437},"resources":{"requests":{"cpu":"111m","memory":"222Mi"},"limits":{"cpu":"9","memory":"9Gi"}}}]}}}}]}
JSON
live_kubectl="${work}/fake-kubectl"
cat > "${live_kubectl}" <<SH
#!/bin/sh
cat "${live_json}"
SH
chmod +x "${live_kubectl}"

live_out="$(COGNEVA_KUBECTL="${live_kubectl}" python3 "${gate}" \
    --workload-resources-json --workload-resources-from "${recorded}" 2>/dev/null)"
python3 - "${live_out}" <<'PY' || { echo "FAIL: live workload reading did not win over the snapshot" >&2; exit 1; }
import json, sys
d = json.loads(sys.argv[1])
c = d.get("cogneva")
assert c == {"requests_cpu": "111m", "requests_memory": "222Mi",
             "limits_cpu": "9", "limits_memory": "9Gi"}, c
assert d.get("cogneva/cogneva") == c, d
assert d.get("cogneva/cogneva//startupProbe", {}).get("requests_cpu") == "7437", d
PY

recorded_out="$(COGNEVA_KUBECTL=false python3 "${gate}" \
    --workload-resources-json --workload-resources-from "${recorded}" 2>/dev/null)"
python3 - "${recorded_out}" <<'PY' || { echo "FAIL: recorded workload snapshot did not produce the renderer shape" >&2; exit 1; }
import json, sys
d = json.loads(sys.argv[1])
for name in ("cogneva", "cogneva-evolution", "cogneva-security-gateway", "cogneva-sandbox-executor"):
    rec = d.get(name)
    assert rec and all(rec.get(k) for k in ("requests_cpu", "requests_memory", "limits_cpu", "limits_memory")), (name, rec)
PY

rc=0
COGNEVA_KUBECTL=false python3 "${gate}" --workload-resources-json \
    --workload-resources-from "${work}/no-such-snapshot" >"${work}/wr.out" 2>"${work}/wr.err" || rc=$?
[ "${rc}" -eq 2 ] || { echo "FAIL: missing both live and snapshot exited ${rc}, want 2" >&2; exit 1; }
grep -q '量不到' "${work}/wr.err" || { echo "FAIL: refusal did not name the missing reading: $(cat "${work}/wr.err")" >&2; exit 1; }
[ -s "${work}/wr.out" ] && { echo "FAIL: refusal printed JSON on stdout" >&2; exit 1; }
echo "ok   workload-resources-json prefers live, falls back to the snapshot, refuses when neither exists"
