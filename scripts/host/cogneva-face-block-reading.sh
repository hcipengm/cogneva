#!/usr/bin/env bash
# 面名这条规则被抄在四处，而这四处谁也 import 不到谁：契约 `ChangeBlock::SHAPE`
# （Rust）、折账函数与两条 CHECK（迁移 SQL）、申报口 `FACE_SHAPE`、投影 `FACE_SHAPE`。
# 这条读数把它们放在一起比，再用**申报口自己那张转写表**把面册里的每个面折一次：
# 折不动的面，它的申报在门口会被退回；走折账那一路则落到 `none`——而 `none` 与
# 「没有文档说过这个变更属于哪个面」是同一个值，于是那一行读起来像没人要的活儿。
#
# 2026-10-23 的形状就是这么坏的：面册加了第十三个面「可评估」，闭集没跟上。当时的修法
# 是让四处逐值相等；现在是让四处**只有形状**——面名不再是一张名单，账存的是文档说的
# 那个名字本身，所以这里比的是形状，不是成员。成员比不了也不该比：一个还没人用过的
# ASCII 名字就是账上新的一面，不需要改代码。
#
# 比三件事：
#   1. 四处写下的形状逐字相等（Rust 的常量、最新那条定义折账函数的迁移、申报口、投影）；
#   2. 面册（平台投影 faces.tsv 的 `kind=face` 行）里的每个面名，都能在申报口的
#      转写表里折成一个满足形状的名字；
#   3. 横切线（`kind=cross`）不进这一格：一条变更归一个面，横切是同一行的第二个问题。
# 正本是**现读**：面册、迁移、两份脚本、Rust 常量。这里不比任何手抄的名册。
#
# 退出码：0 四处同形且每个面折得出；1 有漂移（点名哪一处写的形状不同、哪个面折不动）；
# 2 量不出来（缺面册、缺 cogneva 树、缺任一份，或解析不出形状）。
# 「量不出来」不记绿：那说明这条读数今天没在判。
#
# 用法：bash scripts/host/cogneva-face-block-reading.sh
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/../principles/cogneva-repo.sh"
ROOT="$(cd "$HERE/../.." && pwd)"
if [ -n "${FACES_TSV:-}" ]; then
    FACES="$FACES_TSV"
else
    # shellcheck source=../faces-table.sh
    source "$ROOT/scripts/faces-table.sh"
    faces_table_resolve
    FACES="$FACE_TABLE_PATH"
fi
INTAKE="${INTAKE_PY:-$ROOT/scripts/ledger/ledger-declare.py}"
PROJECTION="${PROJECTION_PY:-$ROOT/scripts/ledger/build-change-ledger.py}"
REL_CONTRACT="crates/cog-core/src/contract/change_ledger.rs"
REL_MIGRATIONS="crates/cog-storage/migrations/postgres"
tree="${COGNEVA_TREE:-}"
if [ -z "$tree" ]; then
    for cand in "$(cogneva_repo_path || true)" "$HOME/cogneva"; do
        if [ -d "$cand/$REL_MIGRATIONS" ]; then tree="$cand"; break; fi
    done
fi

python3 -I - "$tree" "$FACES" "$INTAKE" "$PROJECTION" "$REL_CONTRACT" "$REL_MIGRATIONS" <<'PY'
import ast, os, re, sys

tree, faces_path, intake_path, projection_path, rel_contract, rel_migrations = sys.argv[1:7]

def read(p):
    with open(p, encoding="utf-8") as f:
        return f.read()

def die_unmeasured(what):
    print("face_block_unmeasured=no %s" % what)
    sys.exit(2)

def shape_from_python(path):
    """`FACE_SHAPE = re.compile(r"…")` 的字符串；缺文件或解析不了都算量不出来。"""
    try:
        module = ast.parse(read(path))
    except (OSError, SyntaxError):
        die_unmeasured("no readable %s" % path)
    for node in module.body:
        if not isinstance(node, ast.Assign):
            continue
        if not any(isinstance(t, ast.Name) and t.id == "FACE_SHAPE" for t in node.targets):
            continue
        call = node.value
        if (
            isinstance(call, ast.Call)
            and isinstance(call.func, ast.Attribute)
            and call.func.attr == "compile"
            and call.args
            and isinstance(call.args[0], ast.Constant)
            and isinstance(call.args[0].value, str)
        ):
            return call.args[0].value
    die_unmeasured("no FACE_SHAPE literal in %s" % path)

def shape_from_rust(path):
    """`pub const SHAPE: &str = "…";` 的字符串。行为与它是否一致由仓内测试钉住。"""
    try:
        src = read(path)
    except OSError:
        die_unmeasured("no cogneva tree at %s" % (tree or "<unset>"))
    found = re.findall(r'pub const SHAPE: &str = "([^"]+)";', src)
    if len(found) != 1:
        die_unmeasured("expected one `pub const SHAPE` in %s, found %d" % (path, len(found)))
    return found[0]

def newest_fold_shape():
    """最新一条定义折账函数的迁移里，两条 CHECK 钉的那个形状。"""
    directory = os.path.join(tree or "", rel_migrations)
    try:
        names = sorted(os.listdir(directory))
    except OSError:
        die_unmeasured("no migrations at %s" % directory)
    best = None
    for name in names:
        if not name.endswith(".up.sql"):
            continue
        version = name.split("_")[0]
        if not version.isdigit():
            continue
        sql = read(os.path.join(directory, name))
        if "CREATE OR REPLACE FUNCTION change_ledger_block(" not in sql:
            continue
        if best is None or int(version) > best[0]:
            best = (int(version), name, sql)
    if best is None:
        die_unmeasured("no migration defines change_ledger_block under %s" % directory)
    _version, name, sql = best
    shapes = set(re.findall(r"CHECK \(block ~ '([^']+)'\)", sql))
    if len(shapes) != 1:
        die_unmeasured(
            "migration %s should pin one shape on both the account and the intake, "
            "found %d" % (name, len(shapes))
        )
    return name, shapes.pop()

# 面册：只认 kind=face 的行。横切线不是面，按注释里的口径不进这一格。
try:
    faces_text = read(faces_path)
except OSError:
    die_unmeasured("no faces roster at %s" % faces_path)
faces = []
for line in faces_text.splitlines():
    if not line.strip() or line.lstrip().startswith("#"):
        continue
    cols = line.split("\t")
    if len(cols) < 2:
        continue
    name, kind = cols[0].strip(), cols[1].strip()
    if kind == "face" and name:
        faces.append(name)
if not faces:
    die_unmeasured("no kind=face rows in %s" % faces_path)

# 申报口：折法要用的两张表（转写表与形状）现读，不另抄一份。
try:
    intake_module = ast.parse(read(intake_path))
except (OSError, SyntaxError):
    die_unmeasured("no readable %s" % intake_path)
aliases = None
for node in intake_module.body:
    if isinstance(node, ast.Assign) and any(
        isinstance(t, ast.Name) and t.id == "BLOCK_ALIASES" for t in node.targets
    ):
        aliases = ast.literal_eval(node.value)
if not aliases:
    die_unmeasured("no BLOCK_ALIASES literal in %s" % intake_path)

fold_migration, fold_shape = newest_fold_shape()
shapes = [
    ("rust", shape_from_rust(os.path.join(tree or "", rel_contract)), rel_contract),
    ("sql", fold_shape, "%s/%s" % (rel_migrations, fold_migration)),
    ("intake", shape_from_python(intake_path), "FACE_SHAPE in %s" % intake_path),
    ("projection", shape_from_python(projection_path), "FACE_SHAPE in %s" % projection_path),
]
for which, value, where in shapes:
    print("face_block_%s_shape=%s" % (which, value))

distinct = sorted({value for _which, value, _where in shapes})
if len(distinct) != 1:
    for which, value, where in shapes:
        print("face_block_shape_differs_%s=%s" % (which, value))
    print("face_block_shape_agrees=no")
    print(
        "面名形状在四处不相等：名字过得了其中一处、过不了另一处，就是「申报被退回」或者"
        "「折账时整条语句失败，把后面的行一起卡住」"
    )
    sys.exit(1)
shape = re.compile(distinct[0])
print("face_block_shape_agrees=yes")

# 折法：与申报口同一条——先去内部空格（面册里 `token 管理` 带空格、`token管理` 不带，
# 两者是同一个面），再查转写表，小写兜底，最后按形状判。
def fold(raw):
    """转写表给这个面写的字面量（没写就是 `None`）。

    与申报口同一条折法：先去内部空格（面册里 `token 管理` 带空格、`token管理` 不带，
    两者是同一个面），再查转写表；表里没有的 ASCII 名字就是它自己，中文名则没有答案。
    """
    face = "".join((raw or "").split())
    if face in aliases:
        return aliases[face]
    if face.lower() in aliases:
        return aliases[face.lower()]
    return face.lower() if shape.fullmatch(face.lower()) else None

unmapped, outside = [], []
for face in faces:
    literal = fold(face)
    if literal is None:
        # 折不动：中文名在转写表里没有一行。修法是补一行转写，不是加进某张名单。
        unmapped.append(face)
    elif not shape.fullmatch(literal):
        outside.append("%s->%s" % (face, literal))
print("face_block_faces=%s" % ",".join(faces))
print("face_block_unmapped=%s" % (",".join(unmapped) or "-"))
print("face_block_out_of_shape=%s" % (",".join(outside) or "-"))

ok = not unmapped and not outside
print("face_block_faces_fold=%s" % ("yes" if ok else "no"))
sys.exit(0 if ok else 1)
PY
rc=$?
[ "$rc" -eq 0 ] && echo "FACE BLOCK OK：面名四处同形，面册的每个面都折得出"
[ "$rc" -eq 1 ] && echo "FACE BLOCK 不成立：上面各行点名哪一处形状不同、哪个面折不动"
[ "$rc" -eq 2 ] && echo "FACE BLOCK 量不出来：缺面册、缺树、缺副本或解析不出形状，今天没有判"
exit "$rc"
