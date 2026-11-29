#!/usr/bin/env python3
"""树里不存在没人交代的表：每份 `.tsv`／`.csv` 要么是正本现算的产物，要么是固定的约定。

一张手写的表被谁读、由谁写，在盘上与一份生成物同形；分不开的后果是判词悄悄换了主人。
所以人口**现扫不点名**（每次从树上的扩展名数出来），每份表必须在文件头写一行：

    # hand-table: generated — <写它的脚本路径> — <新鲜度门或它的测试>
    # hand-table: fixed — <哪条协议、数据集或结构约定给了它>

`generated` 的最后一格点名一条「写者停了会红」的门（测试或读数门），不是散文；
`fixed` 的理由必须点名那条约定。归档类的表（`specs/ledger/` 下的账投影与声明、
`internal-docs/` 的现场记录）是历史，不是判据，整片不进人口——它们的存在理由就是
「那一天读到的是这个」，重算或重写都会毁掉它。

退出码：0 每份表都有交代；1 有表没有交代或交代不成形；3 根不在——看不了不是绿。

用法：check-hand-tables.py [--root PATH] [--report]
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ARCHIVE_PREFIXES = ("specs/ledger/", "internal-docs/", ".git/")
MARK = re.compile(r"#\s*hand-table:\s*(generated|fixed)\s*—\s*(.+)$")
HEADER_LINES = 8


def live_tables(root: Path) -> list[Path]:
    out = []
    for path in sorted(list(root.rglob("*.tsv")) + list(root.rglob("*.csv"))):
        rel = str(path.relative_to(root))
        if rel.startswith(ARCHIVE_PREFIXES):
            continue
        out.append(path)
    return out


def declared(path: Path) -> tuple[str, str, int] | None:
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return None
    for number, line in enumerate(lines[:HEADER_LINES], start=1):
        match = MARK.search(line)
        if match:
            return match.group(1), match.group(2).strip(), number
    return None


def judge(path: Path, root: Path) -> list[str]:
    rel = str(path.relative_to(root))
    found = declared(path)
    if found is None:
        return [
            f"{rel}: 一份表没有交代——在文件头写 "
            f"`# hand-table: generated — <写它的脚本> — <新鲜度门>` 或 "
            f"`# hand-table: fixed — <哪条约定给了它>`（归档类放 specs/ledger/ 或 internal-docs/）"
        ]
    kind, reason, number = found
    if kind == "generated":
        parts = [part.strip() for part in reason.split("—")]
        if len(parts) < 2 or not all(parts):
            return [f"{rel}:{number}: generated 要点名写者与新鲜度门两段——{reason}"]
        if "test" not in parts[-1].lower() and "门" not in parts[-1]:
            return [f"{rel}:{number}: generated 的最后一格要点名一条会红的门或测试：{parts[-1]}"]
    elif len(reason) < 8:
        return [f"{rel}:{number}: fixed 的理由要点名那条约定，现在只有「{reason}」"]
    return []


def census(root: Path) -> tuple[list[str], dict[str, int]]:
    if not (root / "scripts").is_dir() and not (root / "crates").is_dir():
        raise FileNotFoundError(f"这不像一棵树：{root}")
    tables = live_tables(root)
    counts = {"tables": len(tables), "generated": 0, "fixed": 0}
    problems: list[str] = []
    for path in tables:
        found = declared(path)
        if found:
            counts[found[0]] += 1
        problems.extend(judge(path, root))
    return problems, counts


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="人手维护的表的普查")
    parser.add_argument("--root", default=str(Path(__file__).resolve().parents[2]))
    parser.add_argument("--report", action="store_true")
    args = parser.parse_args(argv[1:])
    root = Path(args.root).resolve()
    try:
        problems, counts = census(root)
    except FileNotFoundError as error:
        print(f"hand-tables: 没判——{error}", file=sys.stderr)
        return 3
    if args.report:
        print(
            "hand-tables "
            f"tables={counts['tables']} generated={counts['generated']} "
            f"fixed={counts['fixed']} problems={len(problems)}"
        )
    if problems:
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1
    if not args.report:
        print(f"hand-tables: {counts['tables']} 份表都有交代（generated {counts['generated']}，fixed {counts['fixed']}）")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
