#!/usr/bin/env bash
# reading: producer=face_first_reading_consumers
# reading: series=face_first_reading_consumer,face_first_reading_consumers_unread,face_first_reading_consumers_unregistered,face_first_reading_consumers_faces,face_first_reading_consumers_measured
# reading: note=每一面的**第一条读数有没有读者**（四环里唯一还没有读者的那一环）：面表第 10 列点名的那条序列，在公开仓 `deploy/`、`crates/` 与宿主 `scripts/` 三处读者面里点不点得到名。不算读者的四处（登记表、注释、测试、产出者自己）各有夹具一格，2026-10-28 实测踩出来；两本登记表上都找不到名字的面单独标 `unregistered`，不混进「没读者」。判词在 `face_first_reading_consumers_unread` 上：2026-10-28 首跑 2/13（商用交付与可评估共用那一臂评测输出，全树无人读），同日补了消费者之后 0/13——那两条规则是 `CognevaEvalJudgedStalled` 与 `CognevaEvalBenchCasesUnattributed`，所以这一格现在是一条会随新增面无读者而变红的常驻判据，不是一次性普查。读者面还包含公开仓自己的 `scripts/` 与 `.github/`（补之前漏的那两侧方向是「读者变少」，而这条读数最该看见的错正是那个方向）。
# 每一面的**第一条读数**，有没有人读它——四环里唯一还没有读者的那一环。
#
# 为什么只做这一环：另外三环各自已经有主，再写一遍就是第二份正本。生产者由
# `scripts/host/cogneva-reading-witness-reading.sh` 答（名字在不在生产侧），取值由
# `scripts/host/cogneva-governance-face-reading.sh` 答（这一面相距多久没取到），失败判据由
# 判据表（任务图里的一种声明，读者读 `governance project` 写出的平台投影）那一行答。**消费者没有人答**：一条读数长出来、
# 每拍都在印、没有任何规则、面板或代码读它，它在读数面上与「这一面压根没写生产者」逐字
# 同形——都是一条决定也不产生。
#
# 2026-10-28 手量到的形状：第 13 个面「可评估」的首读数 `eval_bench_cases` 有生产者
# （`eval_evidence`）、有取值路径，`grep -rn 'eval_bench_score' .` 在公开仓全树只有一处、
# 命中的是面表夹具；`eval_judged_cases`（商用交付面的首读数）零命中。两个面共用的那一臂
# 评测输出，没有任何读者——这是「面打通了没有」这个问题在消费者那一环上的答案。
#
# 别把这句读成「没人用评测」：公开仓 `scripts/bot_board.py` 确实消费评测结果，只是它读的是
# PR 评论里的 `<!-- cogneva-eval: {json} -->` 那一行，不是这两条序列。同一件事走两条载体，
# 有读者的那条**不经过读数面**——所以 `reader=0` 说的是「这条序列没有读者」，不是「评测没人管」。
#
# 判什么：面 → 首读数（面表投影第 10 列）→ 它属于哪个生产者
# （脚本头里自声明的第四列；平台进程发出的指标不在名册上，另在
# cogneva 的 `crates/cog-core/src/contract/metric_names.rs` 上找名字）→ 这个字面量在
# 三处读者面里点不点得到名：
#
# 「登记过」本身也有三种形状，缺一种就会把登记过的面读成 `unregistered`（2026-10-28
# 第一版把 8/13 面误标成这个，其中 7 个是第一种、1 个是第三种）：
#   1. **序列名**写在脚本头自声明的第四列；
#   2. **族序列上的标签值**——面表那一半是这个形状，源码里发 `readout` 的文件出现这个
#      带引号的名字即算（`credential_surface_live` 是 `cogneva_backup_run_readings` 的一格）；
#   3. **记录规则**的名字——`- record: <名字>` 把查询结果发布成这个序列名，而面表那一列
#      正是当 PromQL 发出去的，所以这是三种里最直接的一种登记（`资源管理`）
#
# 再往下，是「哪些出现算读者」：
#   cogneva `deploy/` 下的 yaml/yml/json（规则、面板、配置）
#   cogneva `crates/` 下的 `.rs`（代码里按名字取值）
#   cogneva `scripts/` 与 `.github/` 下的脚本/工作流（仓侧的板与 CI）
#   宿主树 `scripts/` 下的 `.sh`/`.py`（读数与账）
#
# 公开仓自己的 `scripts/` 与 `.github/` 最初是漏的（2026-10-28 补）：漏掉的方向永远是
# 「读者变少」，而这条读数最该看见的错正是那个方向。补上之后 13 个面的答案没变——两个
# 评测面共用的那一臂仍然零读者——但「没变」是量出来的，不是省下来的。
#
# **不算读者的**（每一条都是 2026-10-28 实测踩出来的，不是想出来的）：
#   * 登记表本身——`scripts/data/*.tsv` 提到这个名字，说的是「世界上该有它」，不是「有人读它」。
#     不排掉这一条，一个读者都没有的面会被读成有 5 个读者（面表、判据表、缺席说明表、
#     例外表、待办表各命中一次）。
#   * 注释——`scripts/host/cogneva-host-readings.sh` 第 47 行有一句注释举了
#     `eval_bench_cases 0` 当例子，于是「没有读者」的那一面被判成有读者。所以逐行读，
#     `#`（shell/yaml/python）与 `//`（rust）开头的行不算。
#   * 测试（.test.sh、.test.py、名字带 _test 的 Rust 用例、/tests/ 下的）与 `internal-docs/`、
#     `specs/`——测试钉的是形状，不是这一面被服务。
#   * 产出它的那个脚本自己——它印这个名字，不是读它。
#
# **`0` 是确定的，`1` 是上界**：宿主读数这一侧知道生产者是谁（登记表点着那个脚本，已排掉），
# 平台指标那一侧不知道——`metric_names.rs` 只登记名字、不登记谁发它，于是发出这条指标的
# 那个 crate 也会被算成一个「读者」。所以 `reader=1` 的含义是「树里至少有一处点到这个名字，
# 可能是它自己的生产者」，`reader=0` 才是没有歧义的那一半：**全树没有一处点名它**。判缺口
# 只认 0；把 1 当成「有人读」的证据，就会把生产者自己读成消费者。
#
# 序列（宿主端点，聚合器补 `producer` 标签）：
#   face_first_reading_consumer{face,series,producer}   逐面 0/1（这一面的首读数有没有读者）
#   face_first_reading_consumers_unread                 没有读者的面数
#   face_first_reading_consumers_faces                  面数（分母）
#   face_first_reading_consumers_measured               这一拍跑成没跑成（1＝跑成）
#
# 为什么不判红：「这一面没人服务」是欠账，不是一次回归。写成退出码它就常红，常红的结局是
# 被跳过；欠账该进告警界（读上面那个计数），不该进退出码。这一条只负责把缺口逐面点出来。
#
# 用法：
#   bash scripts/host/cogneva-face-first-reading-consumers-reading.sh             # key=value
#   bash scripts/host/cogneva-face-first-reading-consumers-reading.sh --prometheus
# 退出码：0 量到了 / 2 用法不对 / 3 读不到（一条序列都不印）。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_FIRST_READING_TREE   经验库根（默认本脚本往上两级）
#   COGNEVA_REPO                  公开仓（默认隔壁的 cogneva）
set -uo pipefail

case "${1:-}" in
"" | --key-value | --prometheus) ;;
*)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# 名册的唯一读法：扫树上那几行自声明。它装在**这一支脚本旁边**，要扫的树另外给（生产上
# 两者同一棵，夹具里分开）。
# 名册读法住在公开仓 `cogneva` 的 `scripts/host/`：按同一个推导器找那份检出
# （显式 COGNEVA_REPO → 与脑仓并排 → 旧布局），不查登记表。
if [ -z "${COGNEVA_READINGS_DECLARED_READER:-}" ]; then
    # shellcheck source=/dev/null
    . "$HERE/../principles/cogneva-repo.sh"
    _cog="$(cogneva_repo_path 2>/dev/null || true)"
    COGNEVA_READINGS_DECLARED_READER="${_cog:+$_cog/scripts/host/cogneva-readings-declared.sh}"
fi
DECLARED_READER="${COGNEVA_READINGS_DECLARED_READER:-}"
[ -n "$DECLARED_READER" ] && [ -f "$DECLARED_READER" ] || {
    echo "unreadable=no-roster-reader（cogneva 检出里没有 scripts/host/cogneva-readings-declared.sh）"
    exit 3
}
# 读数与消费者现在住同一棵树：默认两侧都指本仓（夹具仍分别注入两个根）。
ROOT="$(cd "$HERE/../.." && pwd)"
TREE="${COGNEVA_FIRST_READING_TREE:-$ROOT}"
REPO="${COGNEVA_REPO:-$ROOT}"
MODE="${1:-}"

unreadable() {
    # 读不到时一条序列都不印：印 0 会被读成「每一面都没有读者」，那是另一个结论。
    [ "$MODE" = "--prometheus" ] || printf 'face_first_reading_consumers_measured=0\n'
    printf 'face-first-reading-consumers reading: %s (tree=%s repo=%s)\n' "$*" "$TREE" "$REPO" >&2
    exit 3
}

# shellcheck source=../faces-table.sh
source "$HERE/../faces-table.sh"
faces_table_resolve
FACES="$FACE_TABLE_PATH"
[ -r "$FACES" ] || unreadable "faces.tsv is not readable: $FACES"
[ -d "$REPO/crates" ] || unreadable "the public tree is not a checkout"
command -v python3 >/dev/null 2>&1 || unreadable "python3 is not on PATH"

exec python3 -I - "$MODE" "$TREE" "$REPO" "$DECLARED_READER" "$FACES" <<'PY'
import os, re, subprocess, sys

mode, tree, repo, reader, faces_path = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5]
prom = mode == "--prometheus"


def die(why):
    if not prom:
        print("face_first_reading_consumers_measured=0")
    print(f"face-first-reading-consumers reading: {why} (tree={tree} repo={repo})", file=sys.stderr)
    sys.exit(3)


def tsv(path, min_cols):
    out = []
    try:
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                if line.startswith("#") or not line.strip():
                    continue
                cells = line.rstrip("\n").split("\t")
                if len(cells) >= min_cols:
                    out.append(cells)
    except OSError as exc:
        die(f"cannot read {path}: {exc}")
    return out


# 名册：第 10 列是 `first_reading`——与 `cogneva-governance-face-reading.sh` 同一口径。
faces = [(c[0], c[9]) for c in tsv(faces_path, 10) if c[1] == "face"]
if not faces:
    die("the roster has no face rows")

# 首读数属于哪个生产者：**树上自声明**的第四列（`cogneva-readings-declared.sh` 印的就是
# 与从前那张表同形的四列；`name`、`name=verdict`、`name=conditional:…` 都取等号左边）。
# 走同一支读法而不是自己再扫一遍树：两处各扫一次，改口径时只会改到其中一处。平台进程发
# 的指标长在公开仓的登记表里，不在这一份上，那里生产者名留 `-`，交给第二处判。
def declared_ledger(root, required):
    # 读法那支脚本的**所在**与它要扫的**树**是两件事：生产上 tree 就是读数树的根，夹具里
    # 两者分开（读法还是真的那支，树换成假的）。混成一个路径就只能二选一。
    out = subprocess.run(["bash", reader, "--root", root], capture_output=True, text=True)
    if out.returncode != 0:
        if required:
            # keep: 错误信息里的 stderr 摘要；完整 stderr 由子进程自己留在它的输出里，
            # 这里截前 200 字符是为了不让一行诊断撑满终端，删掉只会让报告难读
            die(f"the tree declares no readings: {out.stderr.strip()[:200]}")
        return []
    rows = []
    for line in out.stdout.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cells = line.split("\t")
        if len(cells) >= 4:
            rows.append(cells)
    return rows


# 会跑读数的树有两棵：本树，与公开仓（评测那几条留在那边，跑法是能力不是私有知识）。
# 只读本树时，一条搬去公开仓的读数在这里读成 `producer=-`，与「这一面压根没人发它」
# 逐字同形。第二棵树读不到只是少了一棵来源，不算这一跑没看成。
host_series = {}
ledger = declared_ledger(tree, True)
if os.path.isdir(os.path.join(repo, "scripts")):
    ledger += declared_ledger(repo, False)
for c in ledger:
    for token in c[3].split(","):
        bare = token.split("=", 1)[0].strip()
        if bare:
            host_series.setdefault(bare, (c[0], c[1].lstrip("./")))

platform_names = ""
try:
    with open(os.path.join(repo, "crates/cog-core/src/contract/metric_names.rs"),
              encoding="utf-8", errors="ignore") as fh:
        platform_names = fh.read()
except OSError:
    die("cannot read the platform metric registry")

# 面表第 10 列写的不全是**序列名**：一半是「族序列上的一个 `readout` 标签值」
# （`credential_surface_live` 就是 `cogneva_backup_run_readings{readout="…"}` 的那一格）。
# 只按序列名判登记，会把这一半整批读成「两本登记表上都没有这个名字」——2026-10-28 第一版
# 正是这样把 8 个面误标成 `unregistered`。所以登记还认第二种形状：某个**发 readout 的**
# 源文件里出现过这个带引号的名字。
readout_names = set()
crates_dir = os.path.join(repo, "crates")
for dirpath, _dirnames, filenames in os.walk(crates_dir):
    # 测试文件不算登记：一份契约测试把序列名抄进去，只是「测试说过这个名字」，与这一面
    # 有没有生产者是两件事。把它们算进来，恰好会把一条**生产者已经不在名册上**的读数
    # 判成「登记过、只是没有读者」——2026-11-04 实测：`eval_judged_cases` 的评测生产者
    # 随公开仓那一笔搬走之后，这个名字只在 `crates/cogneva/tests/` 的契约测试里还出现，
    # 于是这一读数仍报 `unregistered=0`，两个面的首读数同时印 absent 而没有任何一格红。
    if os.sep + "tests" + os.sep in dirpath + os.sep:
        continue
    for name in filenames:
        if not name.endswith(".rs") or name.endswith("_test.rs"):
            continue
        full = os.path.join(dirpath, name)
        try:
            with open(full, encoding="utf-8", errors="ignore") as fh:
                text = fh.read()
        except OSError:
            continue
        if "readout" not in text:
            continue
        for match in re.finditer(r'"([A-Za-z_][A-Za-z0-9_]*)"', text):
            readout_names.add(match.group(1))

# 第三种登记形状：**记录规则**。面表那一列的名字是被当成 PromQL 发出去的，而记录规则
# `- record: <名字>` 正是把一条查询的结果发布成这个序列名的地方——它比前两种更接近
# 「这个面读得到东西」的答案。`资源管理` 的 `buildgate_refused_by_what` 就是这种：宿主
# 脚本给结论（key=value）、记录规则给名字（`sum by (asker, reason) (increase(...))`）。
# 只看两本登记表，这一面会被读成「两处都没有这个名字」——而它其实是三个面里唯一
# 一个已经把名字变成序列的。
recorded_names = set()
for top in ("deploy",):
    for dirpath, _dirnames, filenames in os.walk(os.path.join(repo, top)):
        for name in filenames:
            if not name.endswith((".yaml", ".yml", ".json")):
                continue
            try:
                with open(os.path.join(dirpath, name), encoding="utf-8", errors="ignore") as fh:
                    text = fh.read()
            except OSError:
                continue
            if "record" not in text:
                continue
            for match in re.finditer(r'"record"\s*:\s*"([A-Za-z_:][A-Za-z0-9_:]*)"', text):
                recorded_names.add(match.group(1))
            for line in text.splitlines():
                found = re.match(r'\s*-?\s*record:\s*[\'"]?([A-Za-z_:][A-Za-z0-9_:]*)[\'"]?\s*$', line)
                if found:
                    recorded_names.add(found.group(1))

# 读者面：按目录走一遍，按后缀收，逐行判注释。手抄文件清单会在加了第三个规则库那天静默
# 漏掉它，而漏掉的方向永远是「读者变少」——那正好是这条读数最该看见的错。
SURFACES = (
    (repo, "deploy", (".yaml", ".yml", ".json")),
    (repo, "crates", (".rs",)),
    (repo, "scripts", (".sh", ".py", ".rs")),
    (repo, ".github", (".sh", ".py", ".yml", ".yaml")),
    (tree, "scripts", (".sh", ".py")),
)
SKIP_PREFIX = ("scripts/data/", "internal-docs/", "specs/")
SKIP_MARKERS = (".test.sh", ".test.py", "_test.rs", "/tests/")
COMMENT_PREFIXES = ("#", "//", "--")


def readers(series, producer_script):
    hits = []
    for root, top, suffixes in SURFACES:
        base = os.path.join(root, top)
        for dirpath, _dirnames, filenames in os.walk(base):
            for name in filenames:
                if not name.endswith(suffixes):
                    continue
                full = os.path.join(dirpath, name)
                rel = os.path.relpath(full, root)
                if any(rel.startswith(p) for p in SKIP_PREFIX):
                    continue
                if any(m in rel for m in SKIP_MARKERS):
                    continue
                if producer_script and os.path.normpath(rel) == os.path.normpath(producer_script):
                    continue
                try:
                    with open(full, encoding="utf-8", errors="ignore") as fh:
                        for line in fh:
                            stripped = line.lstrip()
                            if stripped.startswith(COMMENT_PREFIXES):
                                continue
                            if series in line:
                                hits.append(rel)
                                break
                except OSError:
                    continue
    return sorted(hits)


rows = []
for face, series in faces:
    producer_name, producer_script = host_series.get(series, ("-", ""))
    if (producer_name == "-" and f'"{series}"' not in platform_names
            and series not in readout_names and series not in recorded_names):
        # 名字在两本登记表上都找不到：这不是「没有读者」，是「这条首读数没有登记」——
        # 两种缺法，同一格答案会把前者藏进后者里。逐面印 cause，计数只数 reader=0 的。
        cause = "unregistered"
    else:
        cause = ""
    hits = readers(series, producer_script or None)
    rows.append((face, series, producer_name, 1 if hits else 0, hits, cause))

unread = sum(1 for _f, _s, _p, r, _h, _c in rows if not r)
unknown = sum(1 for _f, _s, _p, _r, _h, c in rows if c)

if prom:
    print("# face first-reading consumers: one 0/1 per face, the series and its producer beside it")
    for face, series, producer_name, readable, _hits, cause in rows:
        label = f'face="{face}",series="{series}",producer="{producer_name}"'
        if cause:
            label += f',cause="{cause}"'
        print(f"face_first_reading_consumer{{{label}}} {readable}")
    print(f"face_first_reading_consumers_unread {unread}")
    print(f"face_first_reading_consumers_unregistered {unknown}")
    print(f"face_first_reading_consumers_faces {len(rows)}")
    print("face_first_reading_consumers_measured 1")
else:
    for face, series, producer_name, readable, hits, cause in rows:
        print(f"{face}\tseries={series}\tproducer={producer_name}\treader={readable}"
              f"\treader_files={','.join(hits) if hits else '-'}"
              + (f"\tcause={cause}" if cause else ""))
    print(f"face_first_reading_consumers_unread={unread} "
          f"face_first_reading_consumers_unregistered={unknown} "
          f"face_first_reading_consumers_faces={len(rows)} measured=1")
PY
