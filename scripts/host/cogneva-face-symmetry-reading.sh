#!/usr/bin/env bash
# reading: producer=face_symmetry
# reading: series=face_symmetry,face_symmetry_carried,face_symmetry_carrier_expired,face_symmetry_carrier_files,face_symmetry_carrier_stale=verdict,face_symmetry_ceiling,face_symmetry_declared,face_symmetry_invalid=verdict,face_symmetry_measured,face_symmetry_uncovered,face_symmetry_uncovered_excess=verdict,face_symmetry_unknown=verdict
# reading: note=可观测与告警面·**面名这一环的正本与载体对不对得上**：正本是图里的面节点（读平台投影 faces.tsv），载体是公开仓 `deploy/` 下申报 `cogneva_io_face` 的规则与 `cogneva.json` 里 `infra_watch.rules[].face`。两个方向不对称：载体有、正本没有（`face_symmetry_unknown`）永远是缺陷——一条规则挂着正本不认的名字，与没写面同义；正本有、载体没有（`face_symmetry_uncovered`）是这一面还没有告警规则——每个这样的面要有一份按名字登记、带理由与到期的 `carrier` 豁免（图里），涨过豁免才算新闻。夹具（`tests/`、`*.test.yaml`）里的面名是副本，不算申报。判词：unknown／uncovered_excess／invalid（正本有坏行的那一拍两个计数都不印，别让残缺的分母冒充对齐）
# 面名这一环的正本（图里的面节点，读的是它的投影 faces.tsv）与树内载体申报的面集合，是不是同一批名字。
#
# 为什么需要：告警规则申报的面（`cogneva_io_face` 标签、`infra_watch.rules[].face`）
# 决定「这条响了该谁动」。正本在另一棵树，载体在本仓，两个仓、两批写者。
# 它们之间没有任何静态门：cogneva 的测试只能钉住「Rust 里写的面名 ⊆ 载体声明的面集」，
# 因为它读不到跨仓的那张表。于是「正本把一个面改名、载体没跟」这种事只有一个看得见的
# 后果——那条规则红了以后，读数面报 `face_unknown`，而那是**规则真响之后**才发生的。
# 这条读数把那一格提前：在没有任何规则响的时候，两侧的名字就开始互相对账。
#
# 两个方向不对称，这是整条判据的要点：
#   - 载体里有、正本里没有（`unknown`）：有人手写了一个正本不认的名字。改名没跟、
#     或者拼错了。它**永远**是缺陷——一条规则挂着一个不存在的面，与没写面同义。
#   - 正本里有、载体里没有（`uncovered`）：这一面还没有任何告警规则。这可以是事实
#     （今天两个横切面就没人写规则），所以每个这样的面要有一份**按名字**登记、带理由
#     与到期的豁免（图里 `carrier` 那一型；2026-11-14 前是表头一个总数
#     `# uncovered_ceiling=N`）。写死 0 等于要求今天一次补齐，结局是这条告警从第一天
#     起常红；常红等于没有人因为它而动。按名字登记比总数强在：欠账自己指名道姓，
#     而且到期就自动变成新闻——一个不会再有人续的数字不会遮住下一个面。
#
# 只认「载体」，不认测试夹具：`deploy/` 下 `tests/` 目录与 `*.test.yaml` 是 promtool
# 夹具，它们里的面名是抄来的副本。把副本算进载体，一次改名后夹具里的旧名字会让
# `uncovered` 假性归零——缺口被印成绿。
#
# 序列：
#   face_symmetry_measured          这一拍读到了两侧的输入（1）
#   face_symmetry_declared          正本里的名字数（分母）
#   face_symmetry_carried           载体申报的不同名字数
#   face_symmetry_carrier_files     这一拍扫到几个载体文件（覆盖面：扫到 0 个不是「都申报了」）
#   face_symmetry_unknown           载体有、正本没有的条数（判词，红在它上面）
#   face_symmetry_uncovered         正本有、载体没有的条数（值：欠账本身不是新闻）
#   face_symmetry_ceiling           仍有效的 `carrier` 豁免条数（已承认的欠账）
#   face_symmetry_carrier_expired   已过期、不再豁免任何东西的 `carrier` 条数
#   face_symmetry_carrier_stale     有效豁免里点到名册不认的面（判词，红在它上面——
#                                   一条给不存在的人发的豁免，留着就会遮住下一个面）
#   face_symmetry_uncovered_excess  没有规则又没有有效豁免的面数（判词，红在它上面）
#   face_symmetry_invalid           正本里写不出来的行数（判词：坏行会让上面两个数都不可信，
#                                   所以那一拍不印它们）
#   face_symmetry{face,side}        逐条定位（one-hot，side 取 both／unknown／uncovered）
#
# 用法：
#   bash scripts/host/cogneva-face-symmetry-reading.sh                # key=value
#   bash scripts/host/cogneva-face-symmetry-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿 / 1 红（unknown>0、涨过欠账，或正本有坏行）/ 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_REPO         载体所在的公开仓（默认本仓隔壁的 cogneva）
#   COGNEVA_FACES_TABLE          面名表，直接点名（默认走 `scripts/faces-table.sh` 的推断：
#                                平台投影的 13 列；撑不起这一读法时退 3，不回落手写文件）
#   COGNEVA_FACE_CARRIERS_FILE   豁免行的夹具注入（一行一条 `carrier<TAB>面<TAB>理由<TAB>到期`）；
#                                不给时问图（`scripts/host/cogneva-exemptions-roster.sh`）
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
# 这一份已经住在载体所在的公开仓里：默认就是本树（COGNEVA_REPO 仍可覆盖给夹具）。
REPO="${COGNEVA_REPO:-$ROOT}"
# 面名从哪儿读：平台投影（`governance project` 写出的 13 列 faces.tsv，那才是被评估的那份）。
# 仓里不再有手写名册，投影撑不起这一读法时退 3，说「读不到」，不拿一份残缺的表充数。
#
# 欠账也不从那张表里读（2026-11-14 起）：它是图里 `carrier` 型的豁免，按面名逐条登记、
# 带理由与到期日。于是这一读法只要 13 列就能成立。
# shellcheck source=../faces-table.sh
source "$ROOT/scripts/faces-table.sh"
faces_table_resolve
TABLE="$FACE_TABLE_PATH"
TABLE_SOURCE="$FACE_TABLE_SOURCE"
ROSTER="$HERE/cogneva-exemptions-roster.sh"
CARRIERS_FILE="${COGNEVA_FACE_CARRIERS_FILE:-}"
MODE="${1:-}"

unreadable() {
  # 读不到时一条计数序列都不印：印 0 会被读成「两侧完全对齐」。
  [ "$MODE" = "--prometheus" ] || printf 'face_symmetry_measured=0\n'
  printf 'face-symmetry reading: %s (repo=%s table=%s)\n' "$*" "$REPO" "$TABLE" >&2
  exit 3
}

[ -d "$REPO" ] || unreadable "the carrier tree is not a checkout"
[ -r "$TABLE" ] || unreadable "the canonical face table is not readable"
command -v python3 >/dev/null 2>&1 || unreadable "python3 is not on PATH"

exec python3 - "$MODE" "$REPO" "$TABLE" "$TABLE_SOURCE" "$ROSTER" "$CARRIERS_FILE" <<'PY'
import json, os, re, subprocess, sys, time

mode, repo, table_path, table_source, roster, carriers_file = sys.argv[1:7]
prom = mode == "--prometheus"


def die(why):
    if not prom:
        print("face_symmetry_measured=0")
    print(f"face-symmetry reading: {why} (repo={repo} table={table_path})", file=sys.stderr)
    sys.exit(3)


# ── 正本 ────────────────────────────────────────────────────────────────────
# 一行一个面：第一列名字，第二列 `face`／`cross`。两列都要，因为载体上没有这条分界
# （规则只挂面名），而「这一面是主面还是横切」不影响它对不对账。
KINDS = {"face", "cross"}
declared = []
invalid = []

try:
    with open(table_path, encoding="utf-8") as fh:
        lines = fh.read().splitlines()
except OSError as e:
    die(f"the canonical table cannot be read: {e}")

for lineno, line in enumerate(lines, 1):
    line = line.rstrip("\r")
    if line.lstrip().startswith("#"):
        continue
    if not line.strip():
        continue
    f = line.split("\t")
    if len(f) < 2:
        invalid.append(f"<line {lineno}>: fewer than two columns")
        continue
    name, kind = f[0].strip(), f[1].strip()
    if not name:
        invalid.append(f"<line {lineno}>: empty face name")
        continue
    if kind not in KINDS:
        invalid.append(f"<line {lineno}>: {name!r} is declared as {kind!r}; only face/cross are defined")
        continue
    declared.append(name)

if not declared:
    die("the table declares no face — an empty declaration is not 'nothing is missing'")

seen = set()
uniq = []
for name in declared:
    if name in seen:
        invalid.append(f"{name}: declared twice")
        continue
    seen.add(name)
    uniq.append(name)
declared = uniq

# ── 载体 ────────────────────────────────────────────────────────────────────
# 按**文件自身的形状**认，不按手抄的目录清单：第三个规则库加进来时，手抄的清单会
# 静默漏掉它，而漏掉的后果是「都申报了」。
try:
    tracked = subprocess.run(
        ["git", "-C", repo, "ls-files", "deploy"],
        # 不设内层超时：这一读是一拍的一部分，整拍的壁由生产者单元的 TimeoutStartSec
        # 声明（300s）。内层再钉一个 120 就是一个人拍的数，没有实测导出它。
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True,
    ).stdout.decode("utf-8", "replace").splitlines()
except Exception as e:
    die(f"cannot list the carrier tree: {e}")


def is_fixture(rel):
    """测试夹具里的面名是副本，不是申报。"""
    parts = rel.split("/")
    return "tests" in parts or re.search(r"\.test\.[a-z]+$", rel) is not None


YAML_FACE = re.compile(r"^\s*cogneva_io_face\s*:\s*\"?([^\"\n#]+?)\"?\s*(?:#.*)?$", re.M)


def walk_infra_rules(node):
    """JSON 载体的形状：observability.infra_watch.rules[]，每条带 face。"""
    if not isinstance(node, dict):
        return []
    obs = node.get("observability")
    if not isinstance(obs, dict):
        return []
    watch = obs.get("infra_watch")
    if not isinstance(watch, dict):
        return []
    rules = watch.get("rules")
    return rules if isinstance(rules, list) else []


carried_by_file = {}
for rel in tracked:
    if is_fixture(rel) or not rel.endswith((".yaml", ".yml", ".json")):
        continue
    path = os.path.join(repo, rel)
    if not os.path.isfile(path):
        continue
    try:
        text = open(path, encoding="utf-8", errors="replace").read()
    except OSError:
        continue
    names = set()
    if rel.endswith(".json"):
        try:
            rules = walk_infra_rules(json.loads(text))
        except ValueError:
            rules = []
        for rule in rules:
            face = rule.get("face") if isinstance(rule, dict) else None
            if isinstance(face, str) and face.strip():
                names.add(face.strip())
    else:
        # 整行注释里点到一个面名，不是申报：不摘的话，把规则删了、把解释留在原地，
        # 这条读数还会说那个面有人挂——缺口被印成绿。
        body = "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))
        for m in YAML_FACE.finditer(body):
            value = m.group(1).strip()
            if value:
                names.add(value)
    if names:
        carried_by_file[rel] = names

if not carried_by_file:
    die("no carrier file under deploy/ declares a face — the scan covered nothing, which is not 'everything is aligned'")

carried = set()
for names in carried_by_file.values():
    carried |= names

# ── 欠账：图里的 `carrier` 豁免 ──────────────────────────────────────────────
# 一行一条：kind、面、理由、到期日（最后一天，当天仍在效）。豁免按名字给，不按总数：
# 总数只说明「还差几个」，说不出差的是哪几个，也说不清给的是谁到哪天。
today = time.strftime("%Y-%m-%d", time.gmtime())
if carriers_file:
    carrier_source = "file"
    try:
        carrier_text = open(carriers_file, encoding="utf-8").read()
    except OSError as e:
        die(f"the carrier exemptions cannot be read: {e}")
else:
    carrier_source = "graph"
    try:
        done = subprocess.run(["bash", roster], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE)
    except Exception as e:
        die(f"the exemption roster did not run: {e}")
    if done.returncode != 0:
        why = done.stderr.decode("utf-8", "replace").strip().splitlines()
        die(f"the exemption roster cannot be read: {why[-1] if why else 'rc=%d' % done.returncode}")
    carrier_text = done.stdout.decode("utf-8", "replace")

live_ceiling = {}
carrier_expired = 0
for lineno, line in enumerate(carrier_text.splitlines(), 1):
    if not line.strip() or line.startswith("#"):
        continue
    f = line.split("\t")
    if f[0] != "carrier":
        continue
    if len(f) != 4:
        die(f"carrier exemption line {lineno} has {len(f)} columns, not kind/face/reason/expires_at")
    face, expires = f[1].strip(), f[3].strip()
    if not face:
        die(f"carrier exemption line {lineno} names no face")
    if not re.match(r"^\d{4}-\d{2}-\d{2}$", expires):
        die(f"carrier exemption line {lineno} has expires_at={expires!r}, not a YYYY-MM-DD date")
    if expires < today:
        carrier_expired += 1
        continue
    if face in live_ceiling:
        invalid.append(f"{face}: more than one live carrier exemption")
        continue
    live_ceiling[face] = expires

unknown = sorted(carried - set(declared))
uncovered = sorted(set(declared) - carried)
excess_faces = [f for f in uncovered if f not in live_ceiling]
carrier_stale = sorted(set(live_ceiling) - set(declared))
red = bool(invalid) or bool(unknown) or bool(excess_faces) or bool(carrier_stale)

if prom:
    def g(name, help_, value):
        print(f"# HELP {name} {help_}")
        print(f"# TYPE {name} gauge")
        print(f"{name} {value}")

    # 读的是哪一份要印出来：图投影与仓里的名册是两个写者，对账对的是哪一份不能靠猜。
    print(f"# carrier_tree={repo} table={table_path} table_source={table_source}")
    g("face_symmetry_measured", "Whether this beat could read both sides of the comparison.", 1)
    g("face_symmetry_declared", "Face names the canonical table declares.", len(declared))
    g("face_symmetry_carried", "Distinct face names the in-tree carriers declare.", len(carried))
    g("face_symmetry_carrier_files", "How many carrier files the scan covered.", len(carried_by_file))
    g("face_symmetry_ceiling", "Live `carrier` exemptions: how many declared faces may still have no alert rule.", len(live_ceiling))
    g("face_symmetry_carrier_expired", "Carrier exemptions whose last day in force has passed; they exempt nothing.", carrier_expired)
    g("face_symmetry_carrier_stale", "Live carrier exemptions naming a face the canonical table does not declare.", len(carrier_stale))
    g("face_symmetry_invalid", "Rows of the canonical table that cannot be read; while non-zero the two counts below are not printed.", len(invalid))
    if not invalid:
        g("face_symmetry_unknown", "Faces a carrier declares that the canonical table does not know: a rename nobody followed.", len(unknown))
        g("face_symmetry_uncovered", "Declared faces no carrier rule carries.", len(uncovered))
        g("face_symmetry_uncovered_excess", "Declared faces with no carrier rule and no live carrier exemption.", len(excess_faces))
    print("# HELP face_symmetry Where each face name stands: declared and carried, only declared, or only carried.")
    print("# TYPE face_symmetry gauge")
    for name in declared:
        side = "both" if name in carried else "uncovered"
        print(f'face_symmetry{{face="{name}",side="{side}"}} 1')
    for name in unknown:
        print(f'face_symmetry{{face="{name}",side="unknown"}} 1')
else:
    print(f"measured=1 declared={len(declared)} carried={len(carried)} carrier_files={len(carried_by_file)} "
          f"ceiling={len(live_ceiling)} carrier_expired={carrier_expired} carrier_source={carrier_source} "
          f"table_source={table_source}")
    if invalid:
        print("unknown=unknown uncovered=unknown (the table has malformed rows)")
    else:
        print(f"unknown={len(unknown)} uncovered={len(uncovered)} uncovered_excess={len(excess_faces)} "
              f"carrier_stale={len(carrier_stale)}")
    for rel in sorted(carried_by_file):
        print(f"carrier_file={rel}")
    for name in unknown:
        print(f"unknown_member face={name}")
    for name in uncovered:
        print(f"uncovered_member face={name}")
    for name in excess_faces:
        print(f"unexempted_member face={name}")
    for name in carrier_stale:
        print(f"carrier_stale_member face={name}")
    for why in invalid:
        print(f"invalid_row why={why}")

sys.exit(0 if not red else 1)
PY
