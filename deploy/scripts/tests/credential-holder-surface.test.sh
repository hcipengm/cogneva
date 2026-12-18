#!/usr/bin/env bash
# lane: static
# principle: feedback_a_pinned_reading_that_grows_with_the_tree_must_be_derived_from_it
# check-credential-holder-surface.sh 的定向测试：它判的是"谁碰得到那两个 Secret
# 对象里的哪个键"，而这个面**出错时渲染期没有症状**——多一个持有者清单照旧合法、
# parity 照旧绿、Pod 照常起来，只是那个 Pod 从此握着平台 token。
#
# 为什么要有这份测试：门禁两侧口径不同——「谁在读」是从渲染产物反查的（env 键级、
# 卷 items 键级或整卷、Role 动词且 patch 算写），「谁该读」是键自己头上那行
# `# readers:` 声明的。反查写漏一环就退化成"什么都查不出来还报绿"；声明的解析在
# helm 指令处截断过一次（`{{- if }}` 夹在键之间），截断的后果正是"后面那些键被
# 当成没写读者"。两侧都值得钉住。
#
# 每个用例都在**真树的一份副本**上只改一处，然后断言它红的正是那一处。
#
# 用例：
#   1. 真树 -> 绿，并报出持有者数与写者声明键数（不是空跑）；
#   2. 新出现一个持有者（主应用多挂一个带外键，三形态都改）-> 红，点名那个持有者与键；
#   2b. 只在一种形态里多挂 -> 红，报出形态之间的持有面差异；
#   2c. 整片挂上带外 Secret（整卷/int 对象读法）-> 红，整对象访问只给网关；
#   3. 持有者消失了而声明还在 -> 红，点名那条陈旧的声明；
#   3b. 只允许在指定形态出现的持有者（单副本 postgres 与引导 Job）：存在集合与允许集合
#       不等（只从一种形态里拿掉）-> 红，点名形态集不等的持有者；
#   3c. 反方向：把该持有者搬进不允许的形态，跨形态比较全绿，只有存在集合检查能拦；
#   4. 声明里写了个树上不存在的读者 -> 红（声明漂移）；
#   5. 写者声明的键头上没有 `# readers:` 行 -> 红，点名那个键；
#   6. 读一个没人建的键却不是 optional -> 红，点名工作负载与键；
#   7. 授了 Secret 的 Role 没有 RoleBinding -> 红（谁也用不到的授权）；
#   8. 整对象权限绑到了网关以外的身份 -> 红（代持带外凭证只该有一份）；
#   9. api 路径的代码指针指向不存在的文件 -> 红（指针防锈）；
#   10. api 路径的文件还在、但已不再出现那个键名 -> 红（指针锈成空指针）。
# red-case: 在真树副本上改坏一个持有者或读者声明 → 红并点名那一处
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
# 基线是真树的渲染产物，而产物不进仓：读之前现场生成。生成不出来是「跑不了」
# （exit 2），不是这一条规则红了。
bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" \
    || { echo "真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }
gate="${repo}/deploy/scripts/check-credential-holder-surface.sh"
secret_tpl="deploy/observability/secret-keys-oob.yaml"
# 形态的集合从 `deploy/rendered/` 下真实存在的目录读，不在这里抄一份：抄的那份
# 在新增 profile 后只会覆盖老的三个，用例 2 想在所有形态里挂同一个持有者，于是
# 挂漏的那一种会和其余形态显出差异，用例假红——而红在报「形态之间持有面不一致」，
# 真因是这份名单。下面的 mirror 复制的正是这棵树。
PROFILES=()
for profile_dir in "${repo}"/deploy/rendered/*/; do
    [ -d "${profile_dir}" ] || continue
    PROFILES+=("$(basename "${profile_dir}")")
done
[ "${#PROFILES[@]}" -gt 0 ] || {
    echo "FAIL: deploy/rendered 下一个形态目录都没有——判不了该改哪几种" >&2
    exit 2
}
fail() { echo "FAIL: $*"; exit 1; }

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

mirror() {
  rm -rf "${work}/root"
  mkdir -p "${work}/root/deploy/observability"
  cp -r "${repo}/deploy/rendered" "${work}/root/deploy/rendered"
  cp "${repo}/deploy/observability/secret-keys-internal.yaml" "${repo}/deploy/observability/secret-keys-oob.yaml" "${work}/root/deploy/observability/"
  # api 路径那条路只有代码指针，门禁核两件事：文件在不在树上、文件里还出不出现那个
  # 键名。副本里得把这些文件也摆出来，否则用例 1 会因为"副本里没有源码"而红。
  while read -r ev; do
    [ -n "${ev}" ] || continue
    mkdir -p "${work}/root/$(dirname "${ev}")"
    cp "${repo}/${ev}" "${work}/root/${ev}"
  done < <(grep -ho '(api: [^)]*)' "${repo}/deploy/observability/secret-keys-"*.yaml \
             | sed 's/^(api: *//; s/)$//' | sort -u)
}
mirror

run_gate() { bash "${gate}" "${work}/root" 2>&1; }
edit() { python3 - "$@" <<'PY'
import sys
p, old, new = sys.argv[1], sys.argv[2], sys.argv[3]
s = open(p, encoding="utf-8").read()
if old not in s:
    raise SystemExit(f"副本里没有可替换的锚点（用例失效）：{old!r}")
open(p, "w", encoding="utf-8").write(s.replace(old, new, 1))
PY
}

APP_DEPLOY="deploy/rendered/k3s-single/41-deployment-cogneva.yaml"
# 用例 7 要删的那条 RoleBinding。绑的是**唯一一个今天还有 Secret 权限的角色**：
# llm-admin 那条曾经是它，但读到主应用的那三个读点搬进网关后，它不再授 Secret，
# 再拿它做用例等于删一条本来就不带权限的绑定——门没东西可报，用例就从红变绿。
# 用例本身仍然成立，变的是它必须绑在一个真授了 Secret 的角色上。
SECRETS_ROLE_BINDING="deploy/rendered/k3s-single/17-rolebinding-cogneva-security-gateway.yaml"

# 1) 真树绿，且读数是真读数
out="$(run_gate)" || fail "真树应当绿，实际红：${out}"
grep -q "CREDENTIAL HOLDER SURFACE OK" <<<"${out}" || fail "绿时没有报出判词：${out}"
# 写者声明键数这个测试复刻不出来（复刻一份解析就是第二处正本），所以它在这里只
# 挡两件事：报不出数（空跑）与"解析被截断"——后者报的是个位数或十几。
# **不钉今天这个数**：2026-11-02 加了 backup-password，30 变 31，这一格把一棵
# 完全没问题的树判红，CI 红满一轮，部署器把这一版当作红版本扣住了整条主线。
# 一个随树增长的数字钉死在测试里，涨一次就假红一次；判据写成下界，加键不红、
# 截断仍红（今天 31，下界取 20，两者之间留出加删几个键的余地）。
n=$(grep -oE "写者声明键 [0-9]+ 个" <<<"${out}" | grep -oE "[0-9]+" | head -1)
[ -n "${n}" ] && [ "${n}" -ge 20 ] \
    || fail "绿时没报出写者声明键数（解析可能被截断）：${out}"
# 持有者数同样只钉这一个：它随工作负载增减而变，钉死会在加一个 Deployment 时假红；
# 但一个都不报说明反查退化成空集，那正是"全绿"最危险的模样。
grep -qE "个持有者与键头上的" <<<"${out}" || fail "绿时没报出持有者数：${out}"

# 2) 新出现一个持有者：主应用多挂一个带外键（三种形态都改，才落到声明那一侧）
mirror
for prof in "${PROFILES[@]}"; do
  python3 - "${work}/root/deploy/rendered/${prof}/41-deployment-cogneva.yaml" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().split("\n")
for i, line in enumerate(lines):
    if line.strip() == "- name: COGNEVA_GITHUB_API_BASE":
        indent = line[: len(line) - len(line.lstrip())]
        lines[i:i] = [
            indent + "- name: COGNEVA_LEAKED_TOKEN",
            indent + "  valueFrom:",
            indent + "    secretKeyRef:",
            indent + "      name: cogneva-secrets-oob",
            indent + "      key: github-token",
        ]
        break
else:
    raise SystemExit("副本里没有可插入的锚点，用例失效")
open(p, "w").write("\n".join(lines))
PY
done
out="$(run_gate)" && fail "多出一个持有者时应当红，实际绿：${out}"
grep -q "渲染产物里 Deployment/cogneva 持有 cogneva-secrets-oob/github-token" <<<"${out}" \
  || fail "没点名新的持有者与键：${out}"

# 2b) 只在一种形态里多挂：另一形态的清单里永远看不见，所以要按形态比
mirror

python3 - "${work}/root/deploy/rendered/k3s-single/41-deployment-cogneva.yaml" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().split("\n")
for i, line in enumerate(lines):
    if line.strip() == "- name: COGNEVA_GITHUB_API_BASE":
        indent = line[: len(line) - len(line.lstrip())]
        lines[i:i] = [
            indent + "- name: COGNEVA_LEAKED_TOKEN",
            indent + "  valueFrom:",
            indent + "    secretKeyRef:",
            indent + "      name: cogneva-secrets-oob",
            indent + "      key: github-token",
        ]
        break
else:
    raise SystemExit("副本里没有可插入的锚点，用例失效")
open(p, "w").write("\n".join(lines))
PY
out="$(run_gate)" && fail "只在一种形态里多挂时应当红，实际绿：${out}"
grep -q "\[k3s-single\] 比 \[k3s-multi\] 多一个持有者：Deployment/cogneva 持有" <<<"${out}" \
  || fail "没报出形态之间的持有面差异：${out}"

# 2c) 整片挂上带外 Secret（不经 env 的键级读法）：整对象访问只有网关能有，
#     所以这条不走键头上的声明，走的是「谁都不许整片拿」那条判据。
mirror
for prof in "${PROFILES[@]}"; do
  python3 - "${work}/root/deploy/rendered/${prof}/41-deployment-cogneva.yaml" <<'PY'
import sys, yaml

p = sys.argv[1]
docs = [d for d in yaml.safe_load_all(open(p)) if d]
for d in docs:
    if d.get("kind") == "Deployment" and d["metadata"]["name"] == "cogneva":
        volumes = d["spec"]["template"]["spec"]["volumes"]
        volumes.insert(0, {"name": "leaked-oob", "secret": {"secretName": "cogneva-secrets-oob"}})
with open(p, "w") as fh:
    yaml.safe_dump_all(docs, fh)
PY
done
out="$(run_gate)" && fail "整片挂上带外 Secret 时应当红，实际绿：${out}"
grep -q "Deployment/cogneva 对 cogneva-secrets-oob 有整对象访问（路径 volume，read）" <<<"${out}" \
  || fail "没报出整片挂载的越界：${out}"

# 3) 持有者消失而声明还在
mirror
for prof in "${PROFILES[@]}"; do
  python3 - "${work}/root/deploy/rendered/${prof}/41-deployment-meilisearch.yaml" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().split("\n")
out, skip = [], False
for line in lines:
    if line.strip() == "- name: MEILI_MASTER_KEY":
        skip = True
        continue
    if skip:
        if line.strip().startswith("- name:"):
            skip = False
        else:
            continue
    out.append(line)
open(p, "w").write("\n".join(out))
PY
done
out="$(run_gate)" && fail "持有者消失时应当红，实际绿：${out}"
grep -q "声明 Deployment/meilisearch 读 cogneva-secrets/meili-master-key，渲染产物里找不到这个读者" \
  <<<"${out}" || fail "没点名那条陈旧的声明：${out}"

# 3b) 允许只在指定形态出现的持有者，其存在集合必须与允许集合**相等**：把引导 Job
#     只从 k3s-single 的渲染里拿掉，它还留在 k8s-standard，集合就变成 {k8s-standard}，
#     与允许的 {k3s-single,k8s-standard} 不等——仍要红（两份都在时用例 1 是真绿）。
mirror
rm -f "${work}/root/deploy/rendered/k3s-single/90-job-cogneva-db-role-bootstrap.yaml"
out="$(run_gate)" && fail "形态集不相等时应当红，实际绿：${out}"
grep -q "Job/cogneva-db-role-bootstrap" <<<"${out}" \
  || fail "没点名形态集不等的持有者：${out}"

# 3c) 反方向：把一个只允许在单/standard 出现的持有者（引导 Job）搬进 multi 的渲染，
#     三种形态就都有它、跨形态比较全绿——只有「存在集合==允许集合」这一条能拦。
mirror
cp "${work}/root/deploy/rendered/k3s-single/90-job-cogneva-db-role-bootstrap.yaml" \
   "${work}/root/deploy/rendered/k3s-multi/"
out="$(run_gate)" && fail "持有者漂进不允许的形态时应当红，实际绿：${out}"
grep -q "Job/cogneva-db-role-bootstrap" <<<"${out}" \
  || fail "没点名漂进不允许形态的持有者：${out}"

# 4) 声明里多了一个树上不存在的读者
mirror
edit "${work}/root/deploy/observability/secret-keys-internal.yaml" \
  "# readers: Deployment/cogneva, Deployment/cogneva-edge, CronJob/cogneva-backup — 主应用与边缘副本共用一个会话签名域，令牌在两侧互认" \
  "# readers: Deployment/cogneva, Deployment/cogneva-edge, CronJob/cogneva-backup, Deployment/ghost — 主应用与边缘副本共用一个会话签名域，令牌在两侧互认"
out="$(run_gate)" && fail "声明一个不存在的读者时应当红，实际绿：${out}"
grep -q "声明 Deployment/ghost 读 cogneva-secrets/jwt-secret" <<<"${out}" \
  || fail "没点名那个漂移的读者：${out}"

# 5) 写者声明的键头上没有 readers 行
mirror
edit "${work}/root/${secret_tpl}" \
  "  # readers: Deployment/cogneva-security-gateway — 只此一处读；放带外份是为了不让持内部份的每个业务 Pod 都能整体 get
" ""
out="$(run_gate)" && fail "键头上没有读者声明时应当红，实际绿：${out}"
grep -q "clickhouse-password 上方没有 \`# readers:\` 行" <<<"${out}" \
  || fail "没点名漏声明的键：${out}"

# 6) 读一个没人建的键却不是 optional
mirror
python3 - "${work}/root/${APP_DEPLOY}" <<'PY'
import sys, yaml

p = sys.argv[1]
docs = [d for d in yaml.safe_load_all(open(p)) if d]
hit = False
for d in docs:
    if d.get("kind") != "Deployment":
        continue
    for c in d["spec"]["template"]["spec"].get("containers", []):
        for env in c.get("env", []) or []:
            ref = ((env.get("valueFrom") or {}).get("secretKeyRef") or {})
            if ref.get("key") == "smtp-password":
                ref.pop("optional", None)
                hit = True
    for c in d["spec"]["template"]["spec"].get("initContainers", []) or []:
        for env in c.get("env", []) or []:
            ref = ((env.get("valueFrom") or {}).get("secretKeyRef") or {})
            if ref.get("key") == "smtp-password":
                ref.pop("optional", None)
                hit = True
if not hit:
    raise SystemExit("副本里没有 smtp-password 读点，用例失效")
with open(p, "w") as fh:
    yaml.safe_dump_all(docs, fh)
PY
out="$(run_gate)" && fail "非 optional 读未声明键时应当红，实际绿：${out}"
grep -q "Deployment/cogneva/.*按名读 cogneva-secrets/smtp-password" <<<"${out}" \
  || fail "没点名工作负载与键：${out}"

# 7) 授了 Secret 的 Role 没有 RoleBinding
mirror
rm -f "${work}/root/${SECRETS_ROLE_BINDING}"
out="$(run_gate)" && fail "授权没有持有者时应当红，实际绿：${out}"
grep -q "Role/cogneva-security-gateway 授了 Secret 的 read,write，却没有 RoleBinding" <<<"${out}" \
  || fail "没报出谁也用不到的授权：${out}"

# 8) 整对象权限绑到了网关以外的身份：等于把「代持带外凭证」复制一份
mirror
# 三种形态都改：只改一种会先红在「形态之间持有面不一致」上，那是另一条判据。
for prof in "${PROFILES[@]}"; do
  python3 - "${work}/root/deploy/rendered/${prof}/17-rolebinding-cogneva-security-gateway.yaml" <<'PY'
import sys, yaml

p = sys.argv[1]
docs = [d for d in yaml.safe_load_all(open(p)) if d]
for d in docs:
    if d.get("kind") == "RoleBinding":
        for subject in d.get("subjects") or []:
            if subject.get("name") == "cogneva-security-gateway":
                subject["name"] = "cogneva-evolution"
with open(p, "w") as fh:
    yaml.safe_dump_all(docs, fh)
PY
done
out="$(run_gate)" && fail "整对象权限给了别的身份时应当红，实际绿：${out}"
grep -q "ServiceAccount/cogneva-evolution 对 cogneva-secrets-oob 有整对象访问" <<<"${out}" \
  || fail "没报出越界的整对象授权：${out}"

# 9) api 路径的代码指针锈了（文件不在）
mirror
edit "${work}/root/${secret_tpl}" \
  "(api: crates/cog-gateway/src/git_identity.rs)" \
  "(api: crates/cog-gateway/src/renamed_away.rs)"
out="$(run_gate)" && fail "代码指针指向不存在的文件时应当红，实际绿：${out}"
grep -q "的 API 读点 'crates/cog-gateway/src/renamed_away.rs' 在树上不存在" <<<"${out}" \
  || fail "没报出锈掉的指针：${out}"

# 10) 指针的文件还在，但那个文件已经不读这个键了
mirror
edit "${work}/root/${secret_tpl}" \
  "(api: crates/cog-gateway/src/git_identity.rs)" \
  "(api: crates/cog-gateway/src/contribution_admin.rs)"
out="$(run_gate)" && fail "指针指向的文件不再提这个键时应当红，实际绿：${out}"
grep -q "的 API 读点 'crates/cog-gateway/src/contribution_admin.rs' 里没有出现这个键名" <<<"${out}" \
  || fail "没报出锈成空指针的读点：${out}"

echo "OK: credential-holder-surface 门禁定向测试通过（1 绿 + 11 红，各点名一处）"
