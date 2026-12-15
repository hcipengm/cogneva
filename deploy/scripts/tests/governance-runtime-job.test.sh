#!/usr/bin/env bash
# lane: services
# deps: pyyaml,helm
# principle: feedback_a_test_that_asserts_there_is_still_room_is_pinned_to_its_neighbours
# Deterministic gate for the headroom reading in check-governance-consistency.sh.
#
# The reading that went wrong: the quota headroom was computed over the rendered
# workload set alone, and the one pod the deployer creates at *runtime* -- the
# rollout judgement Job -- is not in any rendered set. It is declared, though: its
# resource face lives in the evolution ConfigMap, which the same render carries.
# Measured live on 2026-09-29: the note printed "headroom 600m" while the namespace
# was at 17/17 during a rollout (steady pods 15000m + judgement Job 2000m), and the
# admission failure landed as `FailedCreate ... exceeded quota: cogneva-quota` which
# the rollout reports as a *timeout*, not as a resource verdict. Two carriers held
# the same figure and disagreed: the ConfigMap said 2000m, the quota comment's
# calibration (and therefore the note) still counted 500m.
#
# The reading is now part of the verdict: the judgement Job runs on every
# rollout, so it is not a "lower bound that might be exceeded on more nodes" but a
# pod that is always there, and the gate goes red once the rendered set plus the
# Job passes the ceiling rather than printing a note and passing. What this test
# pins is that the number is *read from the declaration* (it follows a mutation),
# that crossing the ceiling is red, and that a disabled deployer removes the line
# instead of printing a stale one.
#
# Directions:
#   - the real rendered profiles print the line, and the runtime-inclusive figure
#     equals the rendered-set sum plus the Job's declared limit;
#   - raising the declared limit within the headroom moves the printed number by
#     exactly that much;
#   - raising it past the headroom turns the gate red, naming the quota;
#   - a manifest-declared Job is counted in the lower bound (the note has always
#     claimed "concurrent Jobs count as 1" while the enumeration listed four kinds
#     without Job -- a claim wider than the code);
#   - a disabled deployer removes the line instead of printing a stale one.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
gate="${repo}/deploy/scripts/check-governance-consistency.sh"
fail() { echo "FAIL: $*"; exit 1; }

command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }
export COGNEVA_BIN="${COGNEVA_BIN:-$repo/target/debug/cogneva}"
export COGNEVA_KUBECTL="${COGNEVA_KUBECTL:-false}"
export COGNEVA_IMAGE="${COGNEVA_IMAGE:-localhost:30500/cogneva:local}"
[ -x "$COGNEVA_BIN" ] || { echo "missing dependency: renderer binary $COGNEVA_BIN (cargo build --bin cogneva)" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

# Reads the two cpu numbers the gate prints for the limits face: the rendered-set
# lower bound and the runtime-inclusive one. The `requests` face prints a line of
# the same shape, so the together-line is taken from the block that follows the
# `limits.CPU` line and is required to name the *limit* key -- matching the first
# "把它一起算进来" in the file would silently read the request face instead.
read_cpu() {
  python3 - "$1" <<'PYEOF'
import re, sys

lines = open(sys.argv[1]).read().splitlines()
alone = together = None
for i, line in enumerate(lines):
    m = re.search(r"limits\.CPU 单副本下限和 (\d+)m", line)
    if not m:
        continue
    alone = m.group(1)
    for follow in lines[i + 1:]:
        if "└" not in follow:
            break
        if "ROLLOUT_JOB_CPU_LIMIT" not in follow:
            break
        t = re.search(r"把它一起算进来 (\d+)m vs", follow)
        if t:
            together = t.group(1)
        break
    break
if alone is None:
    sys.exit("the gate printed no limits.CPU lower-bound reading")
print(alone, together or "-")
PYEOF
}

# The quota the gate itself read, in millicores. The over-ceiling leg must be a
# number the gate can see the headroom against, derived from that reading: a
# fixed "9 cores" sat under the ceiling the day the namespace quota was raised,
# and the leg then proved nothing while still looking green.
quota_cpu_m() {
  python3 - "$1" <<'PYEOF'
import re, sys

text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r"limits\.CPU 单副本下限和 \d+m ≤ 配额 (\S+?)，", text)
if not m:
    sys.exit("the gate printed no limits.CPU quota")
raw = m.group(1)
print(int(float(raw[:-1])) if raw.endswith("m") else int(float(raw) * 1000))
PYEOF
}

# The Job's cpu limit: the ConfigMap override when the deployment writes one,
# otherwise the LimitRange Container default that admission puts on it.
declared_cpu_m() {
  python3 - "$1" <<'PYEOF'
import glob, os, sys, yaml

override = default = None
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    for doc in yaml.safe_load_all(open(path)):
        doc = doc or {}
        if doc.get("kind") == "ConfigMap":
            data = doc.get("data") or {}
            if str(data.get("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "")).lower() == "true":
                override = data.get("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT")
        elif doc.get("kind") == "LimitRange":
            for entry in doc.get("spec", {}).get("limits") or []:
                if entry.get("type") == "Container":
                    default = (entry.get("default") or {}).get("cpu")
raw = override if override is not None else default
if raw is None:
    sys.exit("no rollout job cpu limit and no container default")
text = str(raw).strip()
print(int(float(text[:-1])) if text.endswith("m") else int(float(text) * 1000))
PYEOF
}

# 额度里的节点数来自拓扑：CI 上没有集群可读，而 `deploy/rendered` 是别的测试在
# 它自己的输入下留下的树，不是这份测试的夹具。给这份测试渲染自己的树，拓扑写死
# 成 4 节点（与部署的 k3s-multi 同形），预算变异要的余量才是这份树的余量。
rendered="${work}/rendered"
COGNEVA_READY_SERVERS="${COGNEVA_READY_SERVERS:-3}" COGNEVA_NODES="${COGNEVA_NODES:-4}" bash "${repo}/deploy/scripts/render-deploy.sh" --out "${rendered}" >/dev/null 2>&1 \
  || fail "渲染这份测试自己的 profile 失败（COGNEVA_NODES=${COGNEVA_NODES:-4}）"

# 形态的集合从树里读：判不判得出数值由门自己说（没有配额的那一种它印 GOVERNANCE
# SKIP），这里只负责把每一种都交给它。写死几个名字，新增的形态就永远不会被交给门，
# 而「不在名单里」与「判过了且干净」在这条测试里读起来一模一样。
judged=0
for profile_dir in "${rendered}"/*/; do
  [ -d "${profile_dir}" ] || continue
  profile="$(basename "${profile_dir}")"
  dir="${rendered}/${profile}"
  bash "${gate}" "${dir}" > "${work}/${profile}.out" 2>&1 \
    || fail "the gate is red on ${profile}: $(tail -3 "${work}/${profile}.out")"
  if grep -q 'GOVERNANCE SKIP' "${work}/${profile}.out"; then
    # SKIP 也得说清放下了多少：只印一句「无数值可核」时，读者不知道被略过的是
    # 18 个工作负载还是 0 个。
    grep -q '个工作负载' "${work}/${profile}.out" \
      || fail "${profile}: SKIP 没交代这一轮有多少工作负载没有天花板可核"
    echo "OK: ${profile}: 没有配额可核，门自己印了 SKIP（这一种不验数值，但要说清略过了多少）"
    continue
  fi
  judged=$((judged + 1))

  job_m="$(declared_cpu_m "${dir}")"
  read -r alone together < <(read_cpu "${work}/${profile}.out")
  [ "${together}" != "-" ] \
    || fail "${profile}: the gate printed no runtime-inclusive headroom line"
  [ $(( together - alone )) -eq "${job_m}" ] \
    || fail "${profile}: runtime-inclusive ${together}m minus rendered-set ${alone}m is not the declared ${job_m}m"

  # Mutation control: a limit that cannot coincide with anything else in the tree.
  # If the number were a constant, or read from the wrong carrier, this would not
  # move. It moves **down** so it cannot collide with anything: the headroom is
  # shared with two other declared figures, and a value picked to sit "under the
  # ceiling" stops sitting there the moment either of them or the rendered set
  # grows -- which is what happened when the runtime-pod budget was added and the
  # claim store's limits were raised under a fixed 3-core mutation. Lowering the
  # limit only ever increases the headroom, so this leg keeps testing "the number
  # follows the declaration" without also pinning three other figures.
  mutated="${work}/mutated-${profile}"
  cp -r "${dir}" "${mutated}"
  # Change the one declared value in place. Parse the document and rewrite the
  # one data key rather than matching serialiser spelling: helm and the renderer
  # quote scalars differently ('true' vs "true"), and the mutation must follow
  # the declaration, not one renderer's bytes.
  python3 - "${mutated}" "${job_m}" <<'PYEOF'
import glob, os, sys, yaml

target, job_m = os.path.join(sys.argv[1]), int(sys.argv[2])
for path in sorted(glob.glob(os.path.join(target, "*.yaml"))):
    docs = [d for d in yaml.safe_load_all(open(path)) if d]
    hit = False
    for d in docs:
        data = d.get("data") or {}
        if str(data.get("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "")).lower() == "true":
            data["COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT"] = "%dm" % (job_m + 500)
            hit = True
    if hit:
        with open(path, "w") as fh:
            yaml.safe_dump_all(docs, fh)
        break
PYEOF
  if ! bash "${gate}" "${mutated}" > "${work}/mutated-${profile}.out" 2>&1; then
    # 红在这里等于「压低一个它读得到的数也让它红」——读的人需要门上那三行原文才
    # 分得清是变异没落地、还是门因为别的数（投影与清单对不上）拒了。
    fail "the gate is red on the mutated ${profile}: $(tail -5 "${work}/mutated-${profile}.out" | tr '\n' ' ')"
  fi
  read -r _ mutated_together < <(read_cpu "${work}/mutated-${profile}.out")
  [ $(( mutated_together - together )) -eq 500 ] \
    || fail "${profile}: raising the job's limit by 500m moved the reading to ${mutated_together}m from ${together}m"

  # Verdict control: once the rendered set plus the judgement Job passes the
  # ceiling the gate must go red -- the Job is inside the verdict now, not a note.
  # The Job's limit is set to the quota the gate just printed, plus a core: the
  # rendered set only ever adds to that side, so the figure must cross the
  # ceiling whichever way the set moves.
  quota_m="$(quota_cpu_m "${work}/${profile}.out")" \
    || fail "${profile}: the gate printed no quota to push a job past"
  over_cores=$(( quota_m / 1000 + 1 ))
  over="${work}/over-${profile}"
  cp -r "${dir}" "${over}"
  python3 - "${over}" "${over_cores}" <<'PYEOF'
import glob, os, sys, yaml

target = os.path.join(sys.argv[1])
for path in sorted(glob.glob(os.path.join(target, "*.yaml"))):
    docs = [d for d in yaml.safe_load_all(open(path)) if d and d.get("kind")]
    hit = False
    for d in docs:
        data = d.get("data") or {}
        if str(data.get("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "")).lower() == "true":
            data["COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT"] = sys.argv[2]
            hit = True
    if hit:
        with open(path, "w") as fh:
            yaml.safe_dump_all(docs, fh)
PYEOF
  if bash "${gate}" "${over}" > "${work}/over-${profile}.out" 2>&1; then
    fail "${profile}: the gate stayed green while rendered set + judgement Job passed the ceiling"
  fi
  grep -q "已超过配额" "${work}/over-${profile}.out" \
    || fail "${profile}: the over-ceiling gate did not name the quota"

  # Reverse control: with the deployer disabled the Job never exists, so the line
  # must disappear rather than keep printing a number nothing declares.
  off="${work}/off-${profile}"
  cp -r "${dir}" "${off}"
  python3 - "${off}" <<'PYEOF'
import glob, os, sys, yaml

for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    docs = [d for d in yaml.safe_load_all(open(path)) if d and d.get("kind")]
    hit = False
    for d in docs:
        data = d.get("data") or {}
        if "COGNEVA_MAINLINE_DEPLOYER_ENABLED" in data:
            data["COGNEVA_MAINLINE_DEPLOYER_ENABLED"] = "false"
            hit = True
    if hit:
        with open(path, "w") as fh:
            yaml.safe_dump_all(docs, fh)
PYEOF
  bash "${gate}" "${off}" > "${work}/off-${profile}.out" 2>&1 \
    || fail "the gate is red with the deployer disabled on ${profile}"
  read -r _ off_together < <(read_cpu "${work}/off-${profile}.out")
  [ "${off_together}" = "-" ] \
    || fail "${profile}: the runtime-inclusive line is still printed with the deployer disabled"
  echo "OK: ${profile}: rendered-set ${alone}m + judgement Job ${job_m}m = ${together}m, and the reading follows the declaration"
done
# 全跳就等于什么都没验：一个 SKIP 都没留下读数时，这条测试必须自己说出来。
[ "${judged}" -ge 1 ] || fail "没有任何一种形态判出了数值——这一趟什么都没验"

# 空目录不是 SKIP：门读的是渲染产物，「这个 profile 关掉了治理」与「渲染塌成空目录」
# 在产物上同形（都没有 ResourceQuota/LimitRange），靠「连工作负载都没有」分开。
# 不分开时，渲染一步失败、产物空着，本门印一句 SKIP 退 0，下游拿到空清单。
empty="${work}/empty"
mkdir -p "${empty}"
rc=0
missing="$(bash "${gate}" "${empty}" 2>&1)" || rc=$?
[ "${rc}" -ne 0 ] || fail "empty rendered tree: 空目录上退了 0 —— ${missing}"
case "${missing}" in
  *"都没有读到"*) ;;
  *) fail "empty rendered tree: 判词没说是渲染没产出 —— ${missing}" ;;
esac
echo "OK: empty rendered tree: 渲染塌成空目录是红的，不是 SKIP"

# A manifest-declared Job has to move the lower bound: the note has always claimed
# concurrent Jobs count as 1, and until now the enumeration could not see any Job.
synth="${work}/synth"
mkdir -p "${synth}"
job_limit="700m"
cat > "${synth}/10-quota.yaml" <<YAML
apiVersion: v1
kind: ResourceQuota
metadata:
  name: cogneva-quota
  # A zero budget is still a declaration: an absent annotation is an error, not 0.
  annotations:
    cogneva.io/runtime-pods-limits-cpu: "0"
    cogneva.io/runtime-pods-limits-memory: "0"
spec:
  hard:
    limits.cpu: "8"
YAML
cat > "${synth}/11-limits.yaml" <<'YAML'
apiVersion: v1
kind: LimitRange
metadata:
  name: cogneva-limits
spec:
  limits:
    - type: Container
      default:
        cpu: 500m
      defaultRequest:
        cpu: 50m
      max:
        cpu: "4"
      min:
        cpu: 10m
YAML
cat > "${synth}/40-job.yaml" <<YAML
apiVersion: batch/v1
kind: Job
metadata:
  name: a-rolling-job
spec:
  template:
    spec:
      containers:
        - name: c
          image: example.invalid/x:1
          resources:
            limits:
              cpu: ${job_limit}
            requests:
              cpu: 100m
YAML

echo "--- with the Job ---"
bash "${gate}" "${synth}" > "${work}/synth-with.out" 2>&1 || fail "the gate is red on the synthetic tree with a Job"
read -r synth_alone _ < <(read_cpu "${work}/synth-with.out")
[ "${synth_alone}" = "700" ] \
  || fail "a manifest-declared Job with 700m did not enter the limits.cpu lower bound (read ${synth_alone}m)"

echo "--- without the Job ---"
rm "${synth}/40-job.yaml"
bash "${gate}" "${synth}" > "${work}/synth-without.out" 2>&1 || fail "the gate is red on the synthetic tree without a Job"
read -r synth_alone _ < <(read_cpu "${work}/synth-without.out")
[ "${synth_alone}" = "0" ] \
  || fail "the lower bound did not fall back to 0m without the Job (read ${synth_alone}m)"

# The other runtime-born term: pods the operating face creates on demand (the eval
# table, the drill Job). Nothing in the render set declares their size, so the quota
# carries it as an annotation and the gate must fold it into the same inequality.
# Deleting the annotation must be red -- an absent budget read as 0 is exactly the
# reading that said "headroom 1.8Gi" while admission was already refusing the Job.
# Reads the runtime-inclusive figure from the budget line (cpu face).
read_budget_cpu() {
  python3 - "$1" <<'PYEOF'
import re, sys

lines = open(sys.argv[1]).read().splitlines()
for line in lines:
    if "runtime-pods-limits-cpu" not in line or "再计入" not in line:
        continue
    m = re.search(r"= (\d+)m vs 配额", line)
    if m:
        print(m.group(1))
        raise SystemExit
sys.exit("the gate printed no runtime-pod budget line for cpu")
PYEOF
}

budget_cpu_m() {
  python3 - "$1" <<'PYEOF'
import glob, os, sys, yaml

for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    for doc in yaml.safe_load_all(open(path)):
        if (doc or {}).get("kind") != "ResourceQuota":
            continue
        raw = ((doc.get("metadata") or {}).get("annotations") or {}).get(
            "cogneva.io/runtime-pods-limits-cpu")
        if raw is None:
            raise SystemExit("the rendered quota carries no cpu budget annotation")
        text = str(raw).strip()
        print(int(float(text[:-1])) if text.endswith("m") else int(float(text) * 1000))
        raise SystemExit
sys.exit("no ResourceQuota in the rendered set")
PYEOF
}

judged=0
for profile_dir in "${rendered}"/*/; do
  [ -d "${profile_dir}" ] || continue
  profile="$(basename "${profile_dir}")"
  dir="${rendered}/${profile}"
  bash "${gate}" "${dir}" > "${work}/budget-${profile}.out" 2>&1 \
    || fail "the gate is red on ${profile}: $(tail -3 "${work}/budget-${profile}.out")"
  if grep -q 'GOVERNANCE SKIP' "${work}/budget-${profile}.out"; then
    continue
  fi
  judged=$((judged + 1))

  job_m="$(declared_cpu_m "${dir}")"
  bud_m="$(budget_cpu_m "${dir}")"
  read -r alone _ < <(read_cpu "${work}/budget-${profile}.out")
  covered="$(read_budget_cpu "${work}/budget-${profile}.out")"
  [ $(( covered - alone )) -eq $(( job_m + bud_m )) ] \
    || fail "${profile}: budget-inclusive ${covered}m minus rendered-set ${alone}m is not judgement Job ${job_m}m + budget ${bud_m}m"

  # Mutation control: the printed figure follows the annotation, so it cannot be a
  # constant computed from something else.
  mutated="${work}/budget-mut-${profile}"
  cp -r "${dir}" "${mutated}"
  # Change the declared value in place by parsing the document, not by matching
  # serialiser spelling: helm and the renderer quote scalars differently
  # ('0' vs "0"). Re-serialising is semantically the same tree for the gate.
  #
  # The quota goes up by the same core. The projected quota is the declared sum
  # rounded up to whole cores, so its headroom is whatever the rounding left --
  # measured at 400m on this tree, below the 500m this leg adds. An operator who
  # declares room for a runtime pod also raises the ceiling by that much (that is
  # the ordinary procedure the annotation exists to record); mutating only the
  # annotation would test whether the rounding slack happens to exceed the
  # mutation, not whether the reading follows the declaration.
  python3 - "${mutated}" <<'PYEOF'
import glob, os, sys, yaml

for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    docs = [d for d in yaml.safe_load_all(open(path)) if d]
    hit = False
    for d in docs:
        if d.get("kind") != "ResourceQuota":
            continue
        ann = (d.get("metadata") or {}).get("annotations") or {}
        if "cogneva.io/runtime-pods-limits-cpu" not in ann:
            continue
        ann["cogneva.io/runtime-pods-limits-cpu"] = "0.5"
        hard = (d.get("spec") or {}).get("hard") or {}
        raw = str(hard.get("limits.cpu"))
        if raw.endswith("m"):
            hard["limits.cpu"] = f"{int(raw[:-1]) + 1000}m"
        else:
            hard["limits.cpu"] = str(int(raw) + 1)
        hit = True
    if hit:
        with open(path, "w") as fh:
            yaml.safe_dump_all(docs, fh)
        break
else:
    sys.exit("the runtime-pod annotation was mutated but the quota's limits.cpu was not found")
PYEOF
  bash "${gate}" "${mutated}" > "${work}/budget-mut-${profile}.out" 2>&1 \
    || fail "the gate is red on the mutated budget in ${profile}"
  read -r mut_alone _ < <(read_cpu "${work}/budget-mut-${profile}.out")
  mut_covered="$(read_budget_cpu "${work}/budget-mut-${profile}.out")"
  [ $(( mut_covered - mut_alone )) -eq $(( job_m + 500 )) ] \
    || fail "${profile}: setting the budget to 0.5 cores moved the reading to ${mut_covered}m from ${mut_alone}m, not to Job ${job_m}m + 500m"

  # Absence control: no annotation means no declaration, and that is red. Reading it
  # as 0 would restore the pre-incident illusion of headroom.
  gone="${work}/budget-gone-${profile}"
  cp -r "${dir}" "${gone}"
  python3 - "${gone}" <<'PYEOF'
import glob, os, re, sys

pattern = re.compile(r'^[ \t]*"?cogneva\.io/runtime-pods-limits-memory"?[ \t]*:[^\n]*\n', re.M)
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    text = open(path, encoding="utf-8").read()
    replaced = pattern.sub("", text)
    if replaced != text:
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(replaced)
PYEOF
  if bash "${gate}" "${gone}" > "${work}/budget-gone-${profile}.out" 2>&1; then
    fail "${profile}: the gate stayed green with the runtime-pod budget annotation deleted"
  fi
  grep -q "cogneva.io/runtime-pods-limits-memory" "${work}/budget-gone-${profile}.out" \
    || fail "${profile}: the missing-budget verdict did not name the annotation"

  # Verdict control: a budget that no longer fits must turn the gate red, even when
  # the rendered set plus the judgement Job alone still fit.
  over="${work}/budget-over-${profile}"
  cp -r "${dir}" "${over}"
  python3 - "${over}" "${over_cores}" <<'PYEOF'
import glob, os, re, sys

pattern = re.compile(r'(cogneva\.io/runtime-pods-limits-cpu"?[ \t]*:[ \t]*)(?:"[^"\n]*"|[^\s\n]+)')
replacement = '"' + sys.argv[2] + '"'
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.yaml"))):
    text = open(path, encoding="utf-8").read()
    replaced, hits = pattern.subn(lambda m: m.group(1) + replacement, text)
    if hits:
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(replaced)
PYEOF
  if bash "${gate}" "${over}" > "${work}/budget-over-${profile}.out" 2>&1; then
    fail "${profile}: the gate stayed green while rendered set + Job + budget passed the ceiling"
  fi
  grep -q "运行期自建 Pod" "${work}/budget-over-${profile}.out" \
    || fail "${profile}: the over-budget verdict did not name the runtime-pod term"
  echo "OK: ${profile}: budget ${bud_m}m follows the annotation, absence is red"
done
[ "${judged}" -ge 1 ] || fail "没有任何一种形态判出了数值——这一趟什么都没验"

echo "OK: governance runtime-job headroom gate"

# 天花板缺一半时，缺的那一半让对应判据整段跳过，而判词照旧印 OK。模板把
# `type: Container` 与 `type: PersistentVolumeClaim` 两项都无条件写出来，所以
# 产物里少一项是这份产物被改过，不是「这一类的边界不存在」。
half="${work}/ceiling-half"
mkdir -p "${half}"
cat > "${half}/10-quota.yaml" <<'YAML'
apiVersion: v1
kind: ResourceQuota
metadata:
  name: cogneva-quota
  annotations:
    cogneva.io/runtime-pods-limits-cpu: "0"
    cogneva.io/runtime-pods-limits-memory: "0"
spec:
  hard:
    limits.cpu: "8"
    requests.storage: 10Gi
YAML
cat > "${half}/11-limits.yaml" <<'YAML'
apiVersion: v1
kind: LimitRange
metadata:
  name: cogneva-limits
spec:
  limits:
    - type: PersistentVolumeClaim
      max:
        storage: 80Gi
YAML
cat > "${half}/20-claim.yaml" <<'YAML'
apiVersion: v1
kind: PersistentVolumeClaim
metadata:
  name: a-claim
spec:
  resources:
    requests:
      storage: 5Gi
YAML
cat > "${half}/30-deploy.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: an-app
spec:
  replicas: 1
  template:
    spec:
      containers:
        - name: c
          image: example.invalid/x:1
YAML
rc=0
half_out="$(bash "${gate}" "${half}" 2>&1)" || rc=$?
[ "${rc}" -eq 1 ] || fail "ceiling 缺 type: Container 时退了 ${rc}：容器那条不等式整段跳过，判词却是 OK —— ${half_out}"
case "${half_out}" in
  *"没有 type: Container"*) ;;
  *) fail "ceiling 缺 Container 项的判词没点名缺的是哪一项 —— ${half_out}" ;;
esac
echo "OK: a LimitRange without type: Container is red and names the missing half"

# 反过来：有卷声明、天花板里没有装它们的那一项。
cat > "${half}/11-limits.yaml" <<'YAML'
apiVersion: v1
kind: LimitRange
metadata:
  name: cogneva-limits
spec:
  limits:
    - type: Container
      max:
        cpu: "4"
      min:
        cpu: 10m
YAML
rc=0
half_out="$(bash "${gate}" "${half}" 2>&1)" || rc=$?
[ "${rc}" -eq 1 ] || fail "有卷声明但 LimitRange 没有 PVC 项时退了 ${rc} —— ${half_out}"
case "${half_out}" in
  *"没有 type: PersistentVolumeClaim"*) ;;
  *) fail "缺 PVC 项的判词没点名缺的是哪一项 —— ${half_out}" ;;
esac
echo "OK: a LimitRange without type: PersistentVolumeClaim is red when claims are declared"
