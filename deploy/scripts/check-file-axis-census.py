#!/usr/bin/env python3
"""文件拆分普查：按**变更轴**判，不按字节。

判据只有一条：这几部分会不会因为不同原因而改。它判不了机器，所以机器只做两件事：

  * **探针**：找出「一个文件里有多个运行实体」的地方——实体是能自己起来、自己停下的
    执行（`fn main`、注册进 `loop_health` 的循环、服务监听、执行本仓二进制的子进程）；
    探针只用来找到该问的地方，**本身不是判词**：两个实体同属一条轴完全合法。
  * **核对**：被问到的地方（文件头一行）必须已经回答，且回答点名的东西在当前文件里
    真的存在：

        // file-axis: one-axis — 触发: `<同一个开关/配置/请求>`

        // file-axis: multi-axis — 各轴: `<甲>` `<乙>`；未拆因: <类别> — …证人 `<名>`

    `multi-axis` 的未拆因是闭集里的一类（宏作用域 / 可见性 / coherence / include 生成 /
    同生死同一触发），每类要点名一个在该文件里找得到的证人。

判据按**出现形式**认，不按裸子串：`fn main(` 只算定义，注释里的不算；测试那一半
（`#[cfg(test)]` 之后、`crates/*/tests/` 之下）不进人口。
"""

import argparse
import re
import sys
from pathlib import Path

# 运行实体的定义处。每个模式只认定义形态，注释行先被剔掉。
ROOTS = {
    "main": re.compile(r"\bfn\s+main\s*\("),
    "loop": re.compile(r"loop_health::spawn\s*\("),
    "listener": re.compile(r"\b(?:TcpListener|UdpSocket)::bind\s*\("),
    "self_exec": re.compile(
        r"Command::new\s*\(\s*(?:env!\s*\(\s*\"CARGO_BIN_EXE_[^\"]*\"|"
        r"\"cogneva\"|COGNEVA_BIN)"
    ),
}

ANNOTATION = re.compile(r"//\s*file-axis:\s*(one-axis|multi-axis)\s*—\s*(.+)$")
WITNESS = re.compile(r"`([^`]+)`")
# 未拆的类别是闭集：自由文本不是理由。
CLASSES = ("宏作用域", "可见性", "coherence", "include 生成", "同生死同一触发")
HEADER_WINDOW = 80


def production_text(text: str) -> str:
    """去掉每个 `#[cfg(test)]` 起的测试半边（按出现位置截断，够这份普查用）。"""
    cut = text.find("#[cfg(test)]")
    return text[:cut] if cut != -1 else text


def strip_comment_lines(text: str) -> list[str]:
    out = []
    for line in text.splitlines():
        trimmed = line.lstrip()
        if trimmed.startswith("//"):
            out.append("")
            continue
        out.append(line)
    return out


def roots_of(text: str) -> dict[str, int]:
    prod = production_text(text)
    lines = strip_comment_lines(prod)
    joined = "\n".join(lines)
    return {name: len(rx.findall(joined)) for name, rx in ROOTS.items()}


def is_test_file(path: Path, root: Path) -> bool:
    rel = path.relative_to(root)
    return "tests" in rel.parts and rel.parts[0] == "crates"


def annotation_of(text: str) -> tuple[str, str, int] | None:
    """文件头 `HEADER_WINDOW` 行内的那一行声明：(类别, 理由, 行号)。"""
    for number, line in enumerate(text.splitlines(), start=1):
        if number > HEADER_WINDOW:
            break
        match = ANNOTATION.search(line)
        if match:
            return match.group(1), match.group(2).strip(), number
    return None


def judge_file(path: Path, root: Path) -> list[str]:
    text = path.read_text(encoding="utf-8", errors="replace")
    rel = str(path.relative_to(root))
    roots = roots_of(text)
    total = sum(roots.values())
    annotation = annotation_of(text)
    problems = []
    if total <= 1:
        if annotation is not None:
            problems.append(
                f"{rel}:{annotation[2]}: 只有一个运行实体却写了 file-axis 判词——这一处无事可判"
            )
        return problems
    if annotation is None:
        named = ", ".join(f"{k}={v}" for k, v in roots.items() if v)
        problems.append(
            f"{rel}: 一个文件里有 {total} 个运行实体（{named}），没有回答「是不是同一条变更轴」——"
            f"在文件头写 `// file-axis: one-axis — 触发: `<同一个开关/配置/请求>`` 或 "
            f"`// file-axis: multi-axis — 各轴: …；未拆因: <{'、'.join(CLASSES)}> — 证人`"
        )
        return problems
    kind, reason, number = annotation
    if kind == "one-axis":
        if "触发:" not in reason:
            problems.append(f"{rel}:{number}: one-axis 的判词要点名 `触发:`（哪一次变更同时触发它们）")
            return problems
        witnesses = [w for w in WITNESS.findall(reason)]
        body = "\n".join(strip_comment_lines(production_text(text)))
        missing = [w for w in witnesses if w not in body]
        if not witnesses:
            problems.append(f"{rel}:{number}: one-axis 的触发要用反引号点名一个在这一处找得到的东西")
        elif missing:
            problems.append(
                f"{rel}:{number}: 判词点名的 {', '.join(missing)} 在这个文件里找不到（判词要指这里的东西）"
            )
        return problems
    # multi-axis：未拆因落在闭集里，且证人要在文件里。
    if "各轴:" not in reason or "未拆因:" not in reason:
        problems.append(f"{rel}:{number}: multi-axis 要写 `各轴:` 与 `未拆因:` 两段")
        return problems
    why = reason.split("未拆因:", 1)[1]
    if not any(cls in why for cls in CLASSES):
        problems.append(
            f"{rel}:{number}: 未拆因不在闭集里（{('、'.join(CLASSES))}）：{why.strip()[:60]}"
        )
        return problems
    body = "\n".join(strip_comment_lines(production_text(text)))
    axes = reason.split("各轴:", 1)[1].split("未拆因:", 1)[0]
    witnesses = [w for w in WITNESS.findall(axes) if w]
    missing = [w for w in witnesses if w not in body]
    if not witnesses:
        problems.append(f"{rel}:{number}: multi-axis 的 `各轴:` 要用反引号点名各是哪一部分")
    elif missing:
        problems.append(f"{rel}:{number}: `各轴:` 点名的 {', '.join(missing)} 在这个文件里找不到")
    elif len(witnesses) < 2:
        problems.append(f"{rel}:{number}: `各轴:` 至少点名两部分，现在只有 {len(witnesses)}")
    return problems


def census(root: Path) -> tuple[list[str], dict[str, int]]:
    crates = root / "crates"
    if not crates.is_dir():
        raise FileNotFoundError(f"crates/ 不在 {root}")
    problems: list[str] = []
    counts = {"multi_root_files": 0, "one_axis": 0, "multi_axis": 0}
    for path in sorted(crates.rglob("*.rs")):
        if is_test_file(path, root):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        if sum(roots_of(text).values()) >= 2:
            counts["multi_root_files"] += 1
            annotation = annotation_of(text)
            if annotation:
                counts["one_axis" if annotation[0] == "one-axis" else "multi_axis"] += 1
        problems.extend(judge_file(path, root))
    return problems, counts


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="文件拆分普查（按变更轴）")
    parser.add_argument("--root", default=str(Path(__file__).resolve().parents[2]))
    parser.add_argument("--report", action="store_true", help="只印人口读数，不判")
    args = parser.parse_args(argv[1:])
    root = Path(args.root).resolve()
    try:
        problems, counts = census(root)
    except FileNotFoundError as error:
        print(f"file-axis-census: 没判——{error}", file=sys.stderr)
        return 3
    if args.report:
        print(
            "file-axis "
            f"multi_root_files={counts['multi_root_files']} "
            f"one_axis={counts['one_axis']} "
            f"multi_axis={counts['multi_axis']} "
            f"unanswered={len(problems)}"
        )
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 0 if not problems else 1
    print(
        "file-axis: judged "
        f"{counts['multi_root_files']} file(s) with more than one runtime entity "
        f"(one-axis {counts['one_axis']}, multi-axis {counts['multi_axis']})"
    )
    if problems:
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
