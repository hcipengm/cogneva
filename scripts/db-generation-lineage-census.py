#!/usr/bin/env python3
"""生成任务必须沿因果链落在一个意图上：数据面的「没有旁路」这一半。

树上的 `the_generation_trigger_book_only_shrinks_test.rs` 只能看见**构造点**；
一条旁路可以沿用旧的构造点、换一条触发链。这一门问库：每个
生成任务（`input.evolution_mode = generate_change`，按它第一次被定义的那条
`task_defined`）沿 `causation_id` 向上走，链里必须依次经过 `intent_triaged` 与
`intent_received`——任务定义不能跳过接手事实直接扎到到达上。缺任一环的生成任务逐条点名。

判据的起点由数据自己给：**第一条带 `input.intent_id` 的 task_defined** 就是接线
生效的那一刻（存储把这一格写成那条定义事件的 `causation_id`）。它之前的任务没有
可追的边，只进总数；它之后（含这一条）每一条生成任务都必须有意图祖先。没有这样
一条任务时答「量不到」（退 3），不答成 0 条：一门还没开始量的判据不是绿的。

读不到库答「量不到」（非零退出并说明），不答成 0 条。

用法：
    python3 scripts/db-generation-lineage-census.py                    # 打印机读行
    python3 scripts/db-generation-lineage-census.py --check
    python3 scripts/db-generation-lineage-census.py --tasks-file F --since ISO --check
"""
import argparse
import os
import shlex
import subprocess
import sys

# 一次扫描把 (event_id, kind, causation_id) 落进临时表并建索引：事件表本身没有
# event_id 索引（身份在 cogneva_event_identity），逐跳回查会退化成每步一次全表
# 扫描。772k 行的一次扫描 + 索引后整条判据约 12 秒；不建索引时同一条查询二十分钟
# 还没答完（2026-12-10 实测）。
EDGES = """
CREATE TEMP TABLE lineage_edges AS
    SELECT event_id, kind, causation_id FROM cogneva_event;
CREATE INDEX ON lineage_edges (event_id);
"""

# 每个任务看它**第一次**被定义的那条事件：判据问的是「这个任务出生时有没有
# 意图祖先」。之后的每一版状态更新都重写一条 task_defined，按事件数会把同一个
# 旧任务数很多遍，而那些重写也补不回出生时就没有的边。
FIRST_DEF = """
SELECT event_id, task_id, task_kind, at FROM (
  SELECT DISTINCT ON (e.task_id)
         e.event_id,
         e.task_id,
         COALESCE(e.attributes::jsonb #>> '{task,input,task_kind}', '') AS task_kind,
         e.at
    FROM cogneva_event e
   WHERE e.kind IN ('task_defined', 'task.defined')
     AND e.attributes::jsonb #>> '{task,input,evolution_mode}' = 'generate_change'
   ORDER BY e.task_id, e.at ASC, e.event_id ASC
) first_def
"""

GEN = FIRST_DEF + """
 WHERE at >= TIMESTAMPTZ %(since)s
"""

WALK = """
WITH RECURSIVE gen AS (%(gen)s),
walk AS (
  SELECT g.event_id AS here, g.event_id AS origin, 0 AS depth FROM gen g
  UNION ALL
  SELECT le.causation_id, w.origin, w.depth + 1
    FROM walk w
    JOIN lineage_edges le ON le.event_id = w.here
   WHERE le.causation_id IS NOT NULL
     AND w.depth < 16
)
SELECT %(columns)s
  FROM gen g
  LEFT JOIN walk w ON w.origin = g.event_id
  LEFT JOIN lineage_edges le ON le.event_id = w.here
 GROUP BY 1, 2, 3
HAVING NOT (bool_or(le.kind = 'intent_triaged') AND bool_or(le.kind = 'intent_received'))
 ORDER BY 1
 LIMIT %(limit)d
"""

CONTRACT_START = """
SELECT to_char(min(e.at) AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
  FROM cogneva_event e
 WHERE e.kind IN ('task_defined', 'task.defined')
   AND NULLIF(e.attributes::jsonb #>> '{task,input,intent_id}', '') IS NOT NULL
"""


def census_psql() -> list[str]:
    """这一本库怎么问：显式命令优先，否则从活集群里解析 Patroni 的 primary。

    不写死 Pod 名：2026-12 的 Pod 从 `postgres-0` 改名成 `patroni-0/1`，写死的
    那个名字从改名那天起只会答「量不到」。选择子取自 `postgres` Service 的
    selector（`role=primary`），换角色时解析跟着走。
    """
    cmd = os.environ.get("COGNEVA_DB_CENSUS_PSQL", "").strip()
    if cmd:
        return shlex.split(cmd)
    ns = os.environ.get("COGNEVA_NS", "cogneva")
    selector = os.environ.get("COGNEVA_DB_CENSUS_SELECTOR", "role=primary")
    kubectl = ["sudo", "-n", "kubectl", "-n", ns]
    out = subprocess.run(
        kubectl
        + [
            "get",
            "pods",
            "-l",
            selector,
            "-o",
            "jsonpath={.items[0].metadata.name}",
        ],
        capture_output=True,
        text=True,
    )
    pod = out.stdout.strip()
    if out.returncode != 0 or not pod:
        raise SystemExit(
            "generation-lineage-census: 找不到 Patroni primary（选择子 %s）："
            "设 COGNEVA_DB_CENSUS_PSQL 指定读法（量不到不是 0 条）" % selector
        )
    # 读法照旧：进程里的 peer 认证，不搬凭证。Patroni 镜像把 unix socket 放在
    # /tmp（postgres.conf 的 unix_socket_directories），进程以 postgres 用户跑，
    # 同名 OS 用户走 peer 直接进；旧的 `postgres-0` 用的是默认 /run/postgresql，
    # 迁移后那个目录不存在。
    return kubectl + [
        "exec",
        pod,
        "--",
        "psql",
        "-h",
        "/tmp",
        "-U",
        "postgres",
        "-d",
        "cogneva",
    ]


def psql_rows(sql: str) -> list[list[str]]:
    argv = census_psql() + ["-tA", "-F", "|", "-c", sql]
    out = subprocess.run(argv, capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(
            "generation-lineage-census: 库问不动（量不到不是 0 条）：%s"
            % (out.stderr.strip() or out.returncode)
        )
    return [line.split("|") for line in out.stdout.splitlines() if line.strip()]


def read_rows(path: str) -> list[list[str]]:
    return [line.rstrip("\n").split("|") for line in open(path, encoding="utf-8") if line.strip()]


def literal(value: str) -> str:
    return "'" + value.replace("'", "''") + "'"


def contract_start() -> str | None:
    rows = [row for row in psql_rows(CONTRACT_START) if row and row[0].strip()]
    return rows[0][0] if rows else None


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv if argv is None else argv
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--since")
    parser.add_argument("--tasks-file")
    parser.add_argument("--sample", type=int, default=20)
    args = parser.parse_args(argv[1:])

    since = args.since or os.environ.get("COGNEVA_GENERATION_LINEAGE_SINCE")
    if args.tasks_file:
        if args.check and not since:
            print(
                "generation-lineage-census: --tasks-file 没有起点时判不了：夹具行里没有时刻。",
                file=sys.stderr,
            )
            return 3
        rows = read_rows(args.tasks_file)
        generated = len(rows)
        bypass = [row for row in rows if len(row) < 4 or row[3] not in ("t", "true", "True", "1")]
        with_intent = generated - len(bypass)
        without = len(bypass)
    else:
        if not since:
            since = contract_start()
            if not since:
                if args.check:
                    print(
                        "generation-lineage-census: 库里还没有一条带 input.intent_id 的 "
                        "task_defined：接线的起点量不到（量不到不是 0 条）。",
                        file=sys.stderr,
                    )
                    return 3
                # 打印机读行：没有起点时把整段历史数清楚，只作清单，不作判词。
                since = "1970-01-01T00:00:00Z"
        since_sql = literal(since)
        # psql -tA 仍会印 DDL 的命令状态行（`CREATE INDEX`、`SELECT 772349`），
        # 所以按形状取：汇总行是两列数字，明细行是四列。
        totals_sql = EDGES + (
            "WITH RECURSIVE gen AS (" + GEN % {"since": since_sql} + "),\n"
            "walk AS (\n"
            "  SELECT g.event_id AS here, g.event_id AS origin, 0 AS depth FROM gen g\n"
            "  UNION ALL\n"
            "  SELECT le.causation_id, w.origin, w.depth + 1\n"
            "    FROM walk w JOIN lineage_edges le ON le.event_id = w.here\n"
            "   WHERE le.causation_id IS NOT NULL AND w.depth < 16\n"
            ")\n"
            "SELECT (SELECT count(*) FROM gen),\n"
            "       (SELECT count(*) FROM (\n"
            "          SELECT w.origin FROM walk w\n"
            "            JOIN lineage_edges le ON le.event_id = w.here\n"
            "           GROUP BY w.origin\n"
            "          HAVING bool_or(le.kind = 'intent_triaged')\n"
            "             AND bool_or(le.kind = 'intent_received')))"
        )
        rows = [row for row in psql_rows(totals_sql) if len(row) == 2]
        if not rows:
            raise SystemExit("generation-lineage-census: 汇总行读不到；量不到不是 0 条")
        generated, with_intent = int(rows[-1][0]), int(rows[-1][1])
        detail_sql = EDGES + WALK % {
            "gen": GEN % {"since": since_sql},
            "columns": "g.event_id, g.task_id, g.task_kind",
            "limit": max(args.sample, 0),
        }
        bypass = [row for row in psql_rows(detail_sql) if len(row) >= 3]
        without = generated - with_intent

    for row in bypass[: args.sample]:
        event, task, kind = (row + ["", "", ""])[:3]
        print(f"{event}\tgeneration-bypass\ttask={task} kind={kind} 因果链里没有 intent_triaged → intent_received")

    print(
        f"generation-lineage\tsince={since}\tgenerated={generated}"
        f"\twith_intent={with_intent}\twithout_intent={len(bypass)}",
        file=sys.stderr,
    )
    if without > len(bypass):
        print(f"... 其余 {without - len(bypass)} 条同形（见打印机读行）", file=sys.stderr)

    if args.check and without:
        print(
            "生成任务必须落在意图上：没有 intent_triaged → intent_received 祖先的那几条，是另一条触发链。"
            "要么把它们接到意图上，要么删掉那条路。",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
