#!/usr/bin/env python3
"""生成任务必须沿因果链落在一个意图上：数据面的「没有旁路」这一半。

树上的 `the_generation_trigger_book_only_shrinks_test.rs` 只能看见**构造点**；
一条旁路可以沿用旧的构造点、换一条触发链（2026-12-09 的 `dispatch_pass` 正是
自己造了一个新构造点，树门能抓；若它复用既有构造点，树门就看不见）。

这一门问库：每条 `task_defined`（`input.evolution_mode = generate_change`）沿
`causation_id` 向上走，链里必须有一条 `intent_received`。没有意图祖先的生成任务
是「不是意图进来的活」，逐条点名。

读不到库答「量不到」（非零退出并说明），不答成 0 条。

用法：
    python3 scripts/db-generation-lineage-census.py            # 打印机读行
    python3 scripts/db-generation-lineage-census.py --check    # 有旁路即非零
    python3 scripts/db-generation-lineage-census.py --tasks-file F   # 夹具（event_id|task_id|kind|has_intent）
"""
import argparse
import os
import shlex
import subprocess
import sys

LINEAGE_SQL = """
WITH RECURSIVE
gen AS (
  SELECT e.event_id,
         e.subject_id AS task_id,
         e.attributes::jsonb #>> '{task,input,task_kind}' AS task_kind
    FROM cogneva_event e
   WHERE e.kind = 'task_defined'
     AND e.attributes::jsonb #>> '{task,input,evolution_mode}' = 'generate_change'
),
walk AS (
  SELECT g.event_id AS here, g.event_id AS origin, 0 AS depth FROM gen g
  UNION ALL
  SELECT e.causation_id, w.origin, w.depth + 1
    FROM walk w
    JOIN cogneva_event e ON e.event_id = w.here
   WHERE e.causation_id IS NOT NULL
     AND w.depth < 16
)
SELECT g.event_id,
       g.task_id,
       coalesce(g.task_kind, ''),
       bool_or(a.kind = 'intent_received')
  FROM gen g
  JOIN walk w ON w.origin = g.event_id
  LEFT JOIN cogneva_event a ON a.event_id = w.here
 GROUP BY 1, 2, 3
 ORDER BY 1
"""


def psql_rows(sql: str) -> list[list[str]]:
    cmd = os.environ.get("COGNEVA_DB_CENSUS_PSQL", "").strip()
    if cmd:
        argv = shlex.split(cmd) + ["-tA", "-F", "|", "-c", sql]
    else:
        argv = [
            "sudo", "-n", "kubectl", "-n", "cogneva", "exec", "postgres-0", "--",
            "psql", "-U", "cog_user", "-d", "cogneva", "-tA", "-F", "|", "-c", sql,
        ]
    out = subprocess.run(argv, capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(
            "generation-lineage-census: 库问不动（量不到不是 0 条）：%s"
            % (out.stderr.strip() or out.returncode)
        )
    return [line.split("|") for line in out.stdout.splitlines() if line.strip()]


def read_rows(path: str) -> list[list[str]]:
    return [line.rstrip("\n").split("|") for line in open(path, encoding="utf-8") if line.strip()]


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv if argv is None else argv
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--tasks-file")
    args = parser.parse_args(argv[1:])

    rows = read_rows(args.tasks_file) if args.tasks_file else psql_rows(LINEAGE_SQL)
    generated = len(rows)
    bypass = [row for row in rows if len(row) < 4 or row[3] not in ("t", "true", "True", "1")]

    for row in bypass:
        event, task, kind = (row + ["", "", ""])[:3]
        print(f"{event}\tgeneration-bypass\ttask={task} kind={kind} 因果链里没有 intent_received")
    print(f"generation-lineage\tgenerated={generated}\twithout_intent={len(bypass)}", file=sys.stderr)

    if args.check and bypass:
        print(
            "生成任务必须落在意图上：没有 intent_received 祖先的那几条，是另一条触发链。"
            "要么把它们接到意图上，要么删掉那条路。",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
