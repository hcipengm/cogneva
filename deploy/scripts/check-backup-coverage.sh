#!/usr/bin/env bash
# 备份覆盖门：渲染产物里**每一个**被工作负载挂载的 PVC，都要么随备份包走、要么
# 有一句「换机不带它」的判词。
#
# 判面是全部工作负载卷，不再只看数据目录那一个挂载点：SeaweedFS 的对象卷挂在
# 别的路径上，旧判面完全看不见它——「备份照绿、演练照绿、包里少一棵树」正是这张
# 面要防的形状。每一卷的去处只有两种合法值：
#
#   1. 随包：被备份 CronJob 挂走（卷复制、服务级导出、git bundle，形式不限——
#      「包里有它的字节或等价读数」是判据，挂载是形式）；
#   2. 不随包：在 values 的 backup.coverage.notCarried 里登记一句判词
#      （serviceExport = 服务级导出进包 / declaredLossy = 具名损失 /
#      discardable = 可重建）。判词与普查分开：登记处只收判词，「这个卷存在」
#      由渲染物回答，登记表自己不当普查面。
#
# 「每个数据根的一级子目录都被分类过」那一条**不在这里**：分类的判词长在备份
# 逻辑自己旁边（`crates/cogneva/src/backup.rs` 的 `DATA_ROOT_SUBDIRS`），普查
# 面必须跟着代码走，判据在 `crates/cogneva/tests/data_root_subdirs.rs`。这个
# 脚本只管卷。
#
# 备份 Job 自己的工作卷（备份卷——演练也挂同一块）不参与「没人用」的判定：它是
# 这一跑的落点，不是数据根。判词表里的名字在任何一个 profile 的工作负载里都不
# 出现是红——登记了一个不存在的卷，多半是名字 typo，沉默等于那张判词从未被读过。
#
# 用法：
#   bash deploy/scripts/check-backup-coverage.sh            # 人读，差异即失败
#   bash deploy/scripts/check-backup-coverage.sh --json     # 机器读
#   bash deploy/scripts/check-backup-coverage.sh --profile k3s-single
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# 第一个不带 `-` 的参数是仓库根：测试在真树的一份副本上跑这个门，改的是副本。
ARGS=()
for arg in "$@"; do
    case "$arg" in
        -*) ARGS+=("$arg") ;;
        *) ROOT="$arg" ;;
    esac
done
cd "$ROOT"

# 渲染产物不进仓：读之前让 chart 现场生成（输入没变就是一次摘要比较）。
# 夹具树只摆自己判的那几个文件、没有生成器，缺它时按「这里没有产物要生成」跳过。
if [ -f "${ROOT}/deploy/scripts/lib/rendered-cache.sh" ]; then
    # shellcheck source=lib/rendered-cache.sh
    source "${ROOT}/deploy/scripts/lib/rendered-cache.sh"
    ensure_rendered "${ROOT}" || exit $?
fi
command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }
python3 - ${ARGS[@]+"${ARGS[@]}"} <<'PYEOF'
import argparse
import glob
import json
import os
import re
import sys

try:
    import yaml
except ImportError:
    print("缺少依赖：python3-yaml（CI 用 apt-get install python3-yaml）", file=sys.stderr)
    sys.exit(2)

# 备份 / 演练 CronJob 自己的名字：它们的卷声明是「谁被备份」与「这一跑的落点」
# 两张面里的后者，不能把被备份方算进任一边——拿被备份方当自己的判据是自己跟
# 自己比，恒绿。
BACKUP_JOB_NAMES = {
    "cogneva-backup",
    "cogneva-backup-drill",
    "cogneva-backup-worker-copy",
    "cogneva-pg-basebackup",
    "cogneva-object-replicator",
}

# 判词的三种合法出处。取值写错（拼歪的 carriedBy）是登记表自身的坏行，红——
# 它读起来像一种没定义过的出处，而门只认这三种。
VERDICT_KINDS = {"serviceExport", "declaredLossy", "discardable"}

def pod_spec(doc):
    kind = doc.get("kind")
    if kind == "CronJob":
        return doc.get("spec", {}).get("jobTemplate", {}).get("spec", {}).get("template", {}).get("spec", {})
    if kind == "Job":
        return doc.get("spec", {}).get("template", {}).get("spec", {})
    if kind == "Pod":
        return doc.get("spec", {})
    return doc.get("spec", {}).get("template", {}).get("spec", {})


def claims_in(spec):
    """Pod 模板里出现的全部 PVC claim，不管挂在哪个路径。

    判面是「工作负载挂了哪些卷」，不是「挂在哪个路径」：同一个 claim 在备份
    Pod 里换个路径挂是合法的（进化卷与主卷同路径会撞），按路径判会把合法的
    覆盖读成漏挂。
    """
    out = []
    for volume in spec.get("volumes", []) or []:
        claim = (volume.get("persistentVolumeClaim") or {}).get("claimName")
        if claim:
            out.append(claim)
    return out


def volume_template_claims(doc):
    """StatefulSet 的 volumeClaimTemplates 也是持久卷声明。

    实际 PVC 名是 `<模板>-<StatefulSet>-<序号>`；判词表登记的是模板族
    `<模板>-<StatefulSet>`（去掉随副本数变的序号）。`data-nats-cluster` 等
    就是这一列。
    """
    if doc.get("kind") != "StatefulSet":
        return []
    name = (doc.get("metadata") or {}).get("name", "")
    out = []
    for template in (doc.get("spec") or {}).get("volumeClaimTemplates") or []:
        template_name = (template.get("metadata") or {}).get("name")
        if template_name:
            out.append(f"{template_name}-{name}")
    return out


def load_profile(profile_dir):
    """每个带 Pod 模板的对象一行：名字 + 卷声明里的 claim 集合。"""
    workloads = []
    for path in sorted(glob.glob(os.path.join(profile_dir, "*.yaml"))):
        with open(path, encoding="utf-8") as f:
            for doc in yaml.safe_load_all(f):
                if not doc or not doc.get("kind"):
                    continue
                name = (doc.get("metadata") or {}).get("name", "")
                claims = set(claims_in(pod_spec(doc)))
                claims.update(volume_template_claims(doc))
                workloads.append(
                    {
                        "kind": doc["kind"],
                        "name": name,
                        "claims": claims,
                    }
                )
    return workloads


def renderer_verdicts(profile=None):
    """The not-carried verdict table lives in the renderer's coverage policy.

    Read `COVERAGE_COMMON` (and, for the multi-site profile, the extra cache
    claim pushed in `coverage_hash`) from `crates/cogneva/src/render/batch.rs`.
    Fixture trees without the renderer source read an empty table.
    """
    topology = "crates/cog-core/src/topology.rs"
    batch = "crates/cogneva/src/render/batch.rs"
    if not os.path.isfile(batch):
        return {}
    consts = {}
    for path in (topology, batch):
        if not os.path.isfile(path):
            continue
        for line in open(path, encoding="utf-8"):
            m = re.match(r'\s*(?:pub\s+)?const\s+([A-Z0-9_]+)\s*:\s*&str\s*=\s*"([^"]*)"', line)
            if m:
                consts[m.group(1)] = m.group(2)
    text = open(batch, encoding="utf-8").read()
    m = re.search(r"const\s+COVERAGE_COMMON\s*:\s*&\[\(&str,\s*&str\)\]\s*=\s*&\[(.*?)\];", text, re.S)
    if not m:
        return {}
    out = {}
    body = re.sub(
        r"concat!\(([^)]*)\)",
        lambda mm: '"' + "".join(re.findall(r'"([^"]*)"', mm.group(1))) + '"',
        m.group(1),
    )
    for lit, ident, kind in re.findall(r'\(\s*(?:"([^"]+)"|([A-Z0-9_]+))\s*,\s*"([^"]+)"\s*,?\s*\)', body):
        name = lit or consts.get(ident, "")
        if name:
            out[name] = kind
    if profile == "k3s-multi":
        hm = re.search(r"fn\s+coverage_hash.*?if\s+profile\s*==\s*Profile::Multi\s*\{(.*?)\}", text, re.S)
        if hm:
            for lit, ident, kind in re.findall(r'entries\.push\(\(\s*(?:"([^"]+)"|([A-Z0-9_]+))\s*,\s*"([^"]+)"\s*\)\)', hm.group(1)):
                name = lit or consts.get(ident, "")
                if name:
                    out[name] = kind
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--json", action="store_true", help="机器可读输出")
    parser.add_argument("--profile", help="只查一个 profile")
    args = parser.parse_args()

    base_verdicts = renderer_verdicts()
    all_verdicts = dict(base_verdicts)
    bad_verdicts = {
        f"{claim}={kind!r}"
        for claim, kind in base_verdicts.items()
        if kind not in VERDICT_KINDS
    }

    base = "deploy/rendered"
    if not os.path.isdir(base):
        print(f"找不到 {base}/：先跑 bash deploy/scripts/lib/rendered-cache.sh --ensure", file=sys.stderr)
        return 2

    profiles = sorted(
        p for p in glob.glob(os.path.join(base, "*")) if os.path.isdir(p)
    )
    if args.profile:
        profiles = [p for p in profiles if os.path.basename(p) == args.profile]
    if not profiles:
        print("没有可查的 profile", file=sys.stderr)
        return 2

    result = {}
    failed = bool(bad_verdicts)
    seen_claims = set()
    for profile_dir in profiles:
        profile = os.path.basename(profile_dir)
        verdicts = dict(base_verdicts)
        verdicts.update(renderer_verdicts(profile))
        all_verdicts.update(verdicts)
        bad_verdicts.update(
            f"{claim}={kind!r}"
            for claim, kind in verdicts.items()
            if kind not in VERDICT_KINDS
        )
        workloads = load_profile(profile_dir)
        backup = [w for w in workloads if w["name"] == "cogneva-backup"]
        drill = [w for w in workloads if w["name"] == "cogneva-backup-drill"]
        data_side = [w for w in workloads if w["name"] not in BACKUP_JOB_NAMES]

        universe = sorted({c for w in data_side for c in w["claims"]})
        backup_claims = sorted({c for w in backup for c in w["claims"]})
        drill_claims = {c for w in drill for c in w["claims"]}
        seen_claims.update(universe)

        carried = sorted(set(universe) & set(backup_claims))
        verdicted = sorted((set(universe) - set(backup_claims)) & set(verdicts))
        # 没人说过它怎么办：备份没挂、判词表也没登记。空不是绿的那种空。
        unverdicted = sorted(set(universe) - set(backup_claims) - set(verdicts))
        # 两个出处打架：登记了「不随包」，又挂进了备份 Pod。两边必有一边是 lie。
        contradiction = sorted(set(backup_claims) & set(verdicts))
        # 备份挂了、却没有任何工作负载在用（备份卷自己除外——演练也挂它，它是这
        # 一跑的落点不是数据根）。
        extra = sorted((set(backup_claims) - set(universe)) - drill_claims)

        if (
            unverdicted
            or contradiction
            or extra
            or not universe
            or not backup_claims
        ):
            failed = True
        result[profile] = {
            "workload_claims": universe,
            "carried": carried,
            "verdicted": {c: verdicts[c] for c in verdicted},
            "unverdicted": unverdicted,
            "carried_but_verdicted": contradiction,
            "extra": extra,
            "no_backup_mount": not backup_claims,
        }

    # 判词表全局对账：登记了的卷至少在**一个** profile 里被工作负载用到，否则
    # 这张判词从未被任何普查面读过——多半是名字 typo，而 typo 的判词等于没写。
    orphan_verdicts = sorted(set(all_verdicts) - seen_claims)
    if orphan_verdicts:
        failed = True

    if args.json:
        print(
            json.dumps(
                {
                    "profiles": result,
                    "bad_verdict_kinds": bad_verdicts,
                    "orphan_verdicts": orphan_verdicts,
                },
                ensure_ascii=False,
                indent=2,
                sort_keys=True,
            )
        )
    else:
        for kind in bad_verdicts:
            print(f"红: 判词表的 carriedBy 不是三种出处之一：{kind}")
        for claim in orphan_verdicts:
            print(f"红: 判词表登记了 {claim}，但任何一个 profile 的工作负载都没用它（名字 typo？）")
        for profile, row in result.items():
            print(f"[{profile}] 工作负载卷: {', '.join(row['workload_claims']) or '(空)'}")
            print(f"  随包（备份挂载）: {', '.join(row['carried']) or '(空)'}")
            verdict_list = [f"{c}（{row['verdicted'][c]}）" for c in sorted(row["verdicted"])]
            print(f"  判词不随包: {', '.join(verdict_list) or '(空)'}")
            if row["no_backup_mount"]:
                print("  红: 备份 CronJob 没有挂到数据目录（空不是绿）")
            for claim in row["unverdicted"]:
                print(f"  红: {claim} 挂在工作负载上，备份没挂、判词表也没登记——没人说过它换机怎么办")
            for claim in row["carried_but_verdicted"]:
                print(f"  红: {claim} 既在判词表登记不随包、又挂进了备份 Pod——两个出处打架")
            for claim in row["extra"]:
                print(f"  红: {claim} 只在备份 Job 里挂，没有工作负载使用它")
            if not row["workload_claims"]:
                print("  红: 没有任何工作负载挂到数据目录（空不是绿）")
            if not (
                row["unverdicted"]
                or row["carried_but_verdicted"]
                or row["extra"]
                or row["no_backup_mount"]
                or not row["workload_claims"]
            ):
                print("  绿")
    return 1 if failed else 0


sys.exit(main())
PYEOF
