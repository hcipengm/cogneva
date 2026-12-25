#!/usr/bin/env bash
# 员工身份历史：门读「当前 ∪ 历史」，并把读不到当成不可判（exit 2），不是空集。
#
# 判据：流里每一条退场都必须先有一条加入；每一次更名的旧名必须是这个人用过的
# 名字；调用方给出的「当前身份」必须能在当前行或历史里找到出处。旧名不从历史里
# 删除——更名只追加一条事实，名册回答「现在叫什么」，本门回答「曾经叫什么」。
#
# 读数口径：
#   - 库连不上、psql 不在、查询失败、员工族里出现本版读不懂的 step、库里一条
#     员工事实都没有：exit 2（没判成），绝不当绿；
#   - 有形状判不过：exit 1，逐条点名（身份用 sha256 前缀，不把名字原样写进日志）；
#   - 全部对得上：exit 0。
#
# 用法：
#   bash deploy/scripts/check-identity-history.sh [repo-root]
#   COGNEVA_CURRENT_IDENTITIES=$'site-a\nsite-b' bash deploy/scripts/check-identity-history.sh
#
# 环境：
#   COGNEVA_DATABASE_URL / COGNEVA_TEST_DATABASE_URL   只读连接（前者优先）
#   COGNEVA_CURRENT_IDENTITIES                         当前身份，一行一个（可空）
#   COGNEVA_CURRENT_IDENTITIES_FILE                    同上，从文件读
#   COGNEVA_PSQL                                       psql 命令（测试用假 psql）
set -uo pipefail

root="${1:-}"
if [ -z "$root" ]; then
    root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
fi
if [ -z "$root" ] || [ ! -d "$root/deploy/scripts" ]; then
    echo "identity history: not a cogneva tree; not judged" >&2
    exit 2
fi

url="${COGNEVA_DATABASE_URL:-${COGNEVA_TEST_DATABASE_URL:-}}"
if [ -z "$url" ]; then
    echo "identity history: no COGNEVA_DATABASE_URL/COGNEVA_TEST_DATABASE_URL; not judged" >&2
    exit 2
fi

psql_cmd="${COGNEVA_PSQL:-psql}"
read -r -a psql <<<"$psql_cmd"
if ! command -v "${psql[0]}" >/dev/null 2>&1; then
    echo "identity history: ${psql[0]} not found; not judged" >&2
    exit 2
fi
command -v python3 >/dev/null 2>&1 || {
    echo "identity history: python3 not found; not judged" >&2
    exit 2
}

# 这一族词来自 cog-core 的 `kinds_of("employee")`；Rust 侧有一条测试逐个对账，
# 防止这里多写或漏写一个词——读侧自己拼一份 kind 列表，新写的一步会静默消失。
sql="SELECT event_id, at, kind, step, agent_id, attributes::text
       FROM cogneva_event
      WHERE kind IN ('employee_number_allocated', 'employee_retired', 'employee')
      ORDER BY at, event_id"

sep=$'\x1f'
rows="$("${psql[@]}" -X -q -A -t -F "$sep" -v ON_ERROR_STOP=1 -c "$sql" "$url" 2>&1)"
rc=$?
if [ "$rc" -ne 0 ]; then
    echo "identity history: the stream could not be read (psql rc=${rc}); not judged" >&2
    exit 2
fi
if [ -z "$rows" ]; then
    echo "identity history: zero employee facts read; not judged (a read of nothing is not a green)" >&2
    exit 2
fi

current="$rows" python3 - "$root" <<'PY'
import hashlib, json, os, sys
from collections import defaultdict

root = sys.argv[1]
rows = os.environ["current"]
problems = []

def ref(value):
    return hashlib.sha256(value.encode("utf-8", "replace")).hexdigest()[:12]

def not_judged(message):
    print(f"identity history: {message}; not judged", file=sys.stderr)
    sys.exit(2)

names = set()
agent_names = defaultdict(set)
current = {}
events = 0

for line in rows.splitlines():
    if not line:
        continue
    cells = line.split("\x1f")
    if len(cells) != 6:
        not_judged("a row is not six columns")
    event_id, at, kind, step, agent_id, attributes = cells
    try:
        payload = json.loads(attributes or "{}")
    except Exception:
        not_judged("a payload is not JSON")
    events += 1
    names.add(agent_id)
    agent_names[agent_id].add(agent_id)

    if kind == "employee":
        if step == "registered":
            name = payload.get("hostname") or ""
            row = current.setdefault(
                agent_id,
                {"name": None, "number": None, "retired": False},
            )
            if name:
                row["name"] = name
                names.add(name)
                agent_names[agent_id].add(name)
            number = payload.get("number")
            if isinstance(number, int):
                row["number"] = number
            row["retired"] = False
        elif step == "renamed":
            previous = payload.get("previous_name") or ""
            nxt = payload.get("next_name") or ""
            if not previous or not nxt or previous == nxt:
                problems.append(
                    f"rename #{ref(event_id)} is not a rename (empty or same name)"
                )
                continue
            if previous not in agent_names[agent_id] and previous != agent_id:
                problems.append(
                    f"rename of #{ref(agent_id)} starts from a name it never had (#{ref(previous)})"
                )
            agent_names[agent_id].add(previous)
            agent_names[agent_id].add(nxt)
            names.add(previous)
            names.add(nxt)
            if agent_id not in current:
                problems.append(f"rename of #{ref(agent_id)} before any join")
            else:
                current[agent_id]["name"] = nxt
        else:
            not_judged("an employee step this build cannot judge")
    elif kind == "employee_retired":
        row = current.get(agent_id)
        if row is None:
            problems.append(f"retirement of #{ref(agent_id)} before any join")
        else:
            row["retired"] = True
    elif kind == "employee_number_allocated":
        row = current.setdefault(
            agent_id, {"name": None, "number": None, "retired": False}
        )
        number = payload.get("number")
        if isinstance(number, int):
            row["number"] = number
        row["retired"] = False
    else:
        not_judged("a kind outside the employee family")

required = []
required.extend(line.strip() for line in os.environ.get("COGNEVA_CURRENT_IDENTITIES", "").splitlines())
path = os.environ.get("COGNEVA_CURRENT_IDENTITIES_FILE")
if path:
    try:
        with open(path, encoding="utf-8") as handle:
            required.extend(line.strip() for line in handle)
    except OSError as error:
        not_judged(f"current identities file unreadable ({error})")
for value in required:
    if not value:
        continue
    if value not in names and value not in current:
        problems.append(
            f"current identity #{ref(value)} is neither in the current rows nor in history"
        )

if problems:
    print("FAIL: employee identity history is not consistent:", file=sys.stderr)
    for problem in problems:
        print(f"  - {problem}", file=sys.stderr)
    sys.exit(1)

retired = sum(1 for row in current.values() if row["retired"])
print(
    "PASS: identity history covers current union history "
    f"({events} facts, {len(current)} people, {retired} retired, {len(names)} names)"
)
PY
