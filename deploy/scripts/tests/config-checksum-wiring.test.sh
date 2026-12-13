#!/usr/bin/env bash
# lane: services
# deps: helm,pyyaml
# principle: feedback_a_guard_that_nothing_asserts_can_be_deleted_in_silence
# principle: feedback_a_new_rule_lands_in_three_places_and_the_render_freshness_gate_names_the_one_you_forgot
# principle: feedback_a_config_only_revision_does_not_roll_the_running_process
# check-config-checksum-wiring.sh 的定向测试。
#
# 这道门禁守的是一条**只在真升级里才现形**的接线：读同一份配置的工作负载必须带着
# 配置的 sha256 指纹，否则只改配置的那次升级不会换 Pod——配置换了，Pod 还是旧的，
# 而渲染、parity、Pod 状态三面全绿。它的失败方式不是报错，是**没有变化**，所以
# 门禁自己必须能在树被改坏时红，否则它只是一段自我介绍。
#
# 每个用例都在真树的副本上只改一处，然后断言它红的正是那一处：
#   1. 真树 → 绿，并报出消费者条数（不是空跑）；
#   2. 删掉一条消费者的注解 → 红，点名那条工作负载；
#   3. 注解不是 64 位小写十六进制 → 红；
#   4. 同一形态里两条消费者的指纹不等 → 红；
#   5. 一种形态里消费者少于下界 → 红（下界是声明）；
#   6. 所有产物共用一个写死的指纹 → 红（sha256 表达式被换成字面量）；
#   7. 只给 env 配 ConfigMap 的那两条消费者（安全网关、沙箱执行器）之一删注解 → 红；
#   8. 把指纹改回只哈希 app-config.yaml → 红（真渲染两次，只动 env 配置，
#      指纹不变——这正是「配置改了却不滚动」那个失败形状）。
#   9. 只读 searxng-settings 的那条删注解 → 红（配置面是从产物里读出来的；
#      判据写死四个名字时，第五份配置的消费者看不见，这一条会绿）。
# red-case: 删掉一条消费者的配置指纹注解（只改配置的那次升级因此不换 Pod）→ 红并点名该工作负载
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
# 基线是真树的渲染产物，而产物不进仓：读之前现场生成。生成不出来是「跑不了」
# （exit 2），不是这一条规则红了。
bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" \
    || { echo "真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }
gate="${repo}/deploy/scripts/check-config-checksum-wiring.sh"
evolution_single="deploy/rendered/k3s-single/41-deployment-cogneva-evolution.yaml"
main_single="deploy/rendered/k3s-single/41-deployment-cogneva.yaml"
sandbox_single="deploy/rendered/k3s-single/42-statefulset-cogneva-sandbox-executor.yaml"
helper="deploy/helm/cogneva/templates/_helpers.tpl"
pass=0
fail=0
ck() { # $1 名称 $2 期望 0/1 $3 命令输出 $4 退出码
  if [ "$4" -eq "$2" ]; then pass=$((pass + 1)); echo "ok    - $1"; else
    fail=$((fail + 1)); echo "FAIL  - $1（rc=$4，期望 $2）"; echo "$3" | sed 's/^/        /'; fi
}
ck_has() { # $1 名称 $2 子串 $3 输出
  if printf '%s' "$3" | grep -qF -- "$2"; then pass=$((pass + 1)); echo "ok    - $1"; else
    fail=$((fail + 1)); echo "FAIL  - $1（输出里没有「$2」）"; echo "$3" | sed 's/^/        /'; fi
}

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

mirror() {
  rm -rf "${work}/root"
  mkdir -p "${work}/root/deploy"
  cp -r "${repo}/deploy/rendered" "${work}/root/deploy/rendered"
  cp -r "${repo}/deploy/k3s" "${work}/root/deploy/k3s"
  # chart 也要进副本：门禁第二段要真渲染两次，只镜像产物的话那一段没得跑。
  cp -r "${repo}/deploy/helm" "${work}/root/deploy/helm"
}
run() { ROOT="${work}/root" bash "${gate}" "${work}/root" 2>&1 || true; }
rc() { ROOT="${work}/root" bash "${gate}" "${work}/root" >/dev/null 2>&1; echo $?; }

# 1. 真树 → 绿，而且不是空跑
mirror
out="$(run)"
ck "1. 真树：绿" 0 "$out" "$(rc)"
ck_has "1. 报出消费者条数（不是空跑）" "条读 chart 配置的工作负载" "$out"

# 2. 删掉 evolution 的注解 → 红，点名它
mirror
sed -i '/checksum\/config:/d' "${work}/root/${evolution_single}"
out="$(run)"
ck "2. 删掉注解：红" 1 "$out" "$(rc)"
ck_has "2. 点名那条工作负载" "cogneva-evolution" "$out"

# 3. 注解不是 64 位小写十六进制 → 红
mirror
sed -i 's|^\( *\)checksum/config: .*|\1checksum/config: latest|' "${work}/root/${main_single}"
out="$(run)"
ck "3. 指纹不是 sha256：红" 1 "$out" "$(rc)"
ck_has "3. 说清是形状不对" "64 位小写十六进制" "$out"

# 4. 同一形态里两条消费者的指纹不等 → 红
mirror
# 用带字母的值：全数字的十六进制会被 YAML 读成整数（64 个 0 ⇒ 0），那不是被测的形状。
other="$(printf 'a%.0s' $(seq 1 64))"
sed -i "s|^\( *\)checksum/config: .*|\1checksum/config: ${other}|" "${work}/root/${evolution_single}"
out="$(run)"
ck "4. 同一份配置两个指纹：红" 1 "$out" "$(rc)"
ck_has "4. 说清是同一份配置" "指纹不一致" "$out"

# 5. 一种形态里的消费者少到跌破下界 → 红（下界是声明）
#    真树下界是 4 条，实际是 5 条（主应用、evolution、安全网关、沙箱执行器、
#    searxng），所以删一条跌不破——删两条。这一格判的是「下界这个声明还在被
#    核对」，不是「恰好删掉哪一条」。
mirror
rm -f "${work}/root/${evolution_single}" "${work}/root/${sandbox_single}"
out="$(run)"
ck "5. 消费者只剩一条：红" 1 "$out" "$(rc)"
ck_has "5. 报出下界" "下界是 4" "$out"

# 6. 所有产物共用一个写死的指纹 → 红
mirror
frozen="$(printf 'f%.0s' $(seq 1 64))"
find "${work}/root/deploy/rendered" "${work}/root/deploy/k3s" -name '*.yaml' -print0 |
  while IFS= read -r -d '' f; do
    sed -i "s|^\( *\)checksum/config: .*|\1checksum/config: ${frozen}|" "$f"
  done
out="$(run)"
ck "6. 写死的字面量：红" 1 "$out" "$(rc)"
ck_has "6. 说清是全等" "写死的字面量" "$out"

# 7. 只读 env 那份配置的工作负载删掉注解 → 红
#    这一条在门禁只管 cogneva-json 时是绿的：沙箱执行器只经 envFrom 取
#    cogneva-config，不挂任何卷，旧口径根本看不见它。
mirror
sed -i '/checksum\/config:/d' "${work}/root/${sandbox_single}"
out="$(run)"
ck "7. 只读 env 配置的那条删注解：红" 1 "$out" "$(rc)"
ck_has "7. 点名沙箱执行器" "cogneva-sandbox-executor" "$out"
ck_has "7. 说清它读的是哪份配置" "cogneva-config" "$out"

# 8. 指纹改回只哈希卷里那份（app-config.yaml）→ 红
#    产物里四条注解仍然齐、仍然同值，第一段全绿；红的是第二段——真渲染两次，
#    只动 env 配置，指纹不变。这就是「配好地址、升级成功、Pod 一个没换」。
mirror
sed -i 's|{{- $env := include (print $.Template.BasePath "/configmap.yaml") . -}}|{{- $env := "" -}}|' \
  "${work}/root/${helper}"
out="$(run)"
ck "8. 指纹不跟 env 配置变：红" 1 "$out" "$(rc)"
ck_has "8. 点名哪份配置变了却没进指纹" "只改 cogneva-config 的内容" "$out"

# 9. searxng 也是配置消费者：它只挂 searxng-settings，不读主配置。
#    这一条守的是「配置面从产物里读出来」——判据里写死四个名字时，第五份配置的
#    消费者根本不在判据里，删掉它的指纹这道门照样全绿，而改 values 里的引擎设置
#    之后 Pod 一个都不换。
searxng_single="deploy/rendered/k3s-single/41-deployment-searxng.yaml"
mirror
sed -i '/checksum\/config:/d' "${work}/root/${searxng_single}"
out="$(run)"
ck "9. 只读 searxng-settings 的那条删注解：红" 1 "$out" "$(rc)"
ck_has "9. 点名 searxng 与它读的那份配置" "searxng 读 searxng-settings" "$out"

printf '\n%s\n' "通过 ${pass}，失败 ${fail}"
[ "${fail}" -eq 0 ]
