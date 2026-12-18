#!/usr/bin/env python3
"""Every must-green gate names the fixture that turns it red.

N126's census. CI decides what may land; every gate CI runs is must-green by
definition — a red one holds the deployment. A gate whose failure nobody has
ever seen is a gate nobody knows the shape of: it can be green because its
input was never broken, and the first red is discovered on a push that had
nothing to do with it.

The criterion is decidable from the tree, so the census can be a gate itself:

  * the gate is one CI invokes (parsed from ``.github/workflows/ci.yml``);
  * it has a test (``check-foo.sh`` -> ``tests/foo.test.sh``; a test is its
    own test; ``scripts/host/foo.sh`` -> ``scripts/host/foo.test.sh``);
  * that test declares the fixture it breaks with a line starting
    ``# red-case:`` — the declaration is what makes the red case reviewable,
    and running the test (CI already does) is what proves it passes today.

The ratchet keeps today's gaps from silently staying: ``must-green-red-cases.baseline``
lists the (gate, kind) pairs that existed when the census landed. A new gate
without a declared red case is a gap *not* in the baseline and fails the
census; the baseline only shrinks.

Exit codes: 0 judged and no new gaps; 1 judged, new gaps (listed); 3 the
workflow or the tree could not be read — unmeasured is not green.
"""

import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
WORKFLOW = ROOT / ".github/workflows/ci.yml"
BASELINE = ROOT / "deploy/observability/ops/baselines/must-green-red-cases.baseline"

GATE_RE = re.compile(
    r"(?:bash\s+|python3\s+-I\s+|python3\s+|python\s+)"
    r"(deploy/scripts/(?:check-[\w-]+\.(?:sh|py)|tests/[\w-]+\.test\.sh)"
    r"|scripts/[\w/-]+\.(?:sh|py))"
)
RED_CASE_RE = re.compile(r"^#[ \t]*red-case:", re.MULTILINE)




def _ensure_generated_observability():
    import subprocess
    cache = ROOT / "deploy/scripts/lib/rendered-cache.sh"
    if cache.is_file():
        subprocess.run(["bash", str(cache), "--ensure", str(ROOT)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


_ensure_generated_observability()

def gates_from_workflow(text: str) -> list[str]:
    seen: dict[str, None] = {}
    for match in GATE_RE.finditer(text):
        seen.setdefault(match.group(1), None)
    return sorted(seen)


def test_of(gate: str) -> pathlib.Path:
    path = pathlib.Path(gate)
    if path.name.endswith(".test.sh"):
        return ROOT / path
    if "deploy/scripts/" in gate:
        name = path.name
        stem = name.rsplit(".", 1)[0]
        tests = ROOT / "deploy/scripts/tests"
        # 两种命名都合法：门自己的测试有的保留 `check-` 前缀
        # （`check-foo.sh` -> `check-foo.test.sh`），有的去掉它（`foo.test.sh`）。
        # 先认保留前缀的，再认去掉的——只认一种会把「有测试」报成「没有」。
        for candidate in (tests / f"{stem}.test.sh", tests / f"{stem.removeprefix('check-')}.test.sh"):
            if candidate.is_file():
                return candidate
        # 第三种合法形状：测试名与门名对不上，但文件里点名了这道门（按路径引用）。
        # 名字不是锚点，调用才是；按引用找一遍，比在基线里记一条别名诚实。
        for directory in (
            ROOT / "deploy/scripts/tests",
            ROOT / ".github/scripts/tests",
            ROOT / "scripts",
        ):
            if not directory.is_dir():
                continue
            for candidate in sorted(directory.rglob("*.test.sh")):
                try:
                    text = candidate.read_text(errors="replace")
                    if gate in text or path.name in text:
                        return candidate
                except OSError:
                    continue
        return tests / f"{stem.removeprefix('check-')}.test.sh"
    # scripts/host/foo.sh -> scripts/host/foo.test.sh；没有同名测试时按引用找
    # （测试常常住在 deploy/scripts/tests 下，按路径点名这道门）。
    sibling = (ROOT / path).with_suffix(".test.sh")
    if sibling.is_file():
        return sibling
    # 先认同名测试（门在 scripts/、测试住在 deploy/scripts/tests/ 的同名文件），
    # 再按引用找——按引用找时也要取**独占**这一道门的那个，不是先撞上的那个。
    for directory in (
        ROOT / "deploy/scripts/tests",
        ROOT / ".github/scripts/tests",
        ROOT / "scripts",
    ):
        exact = directory / f"{path.stem}.test.sh"
        if exact.is_file():
            return exact
    for directory in (
        ROOT / "deploy/scripts/tests",
        ROOT / ".github/scripts/tests",
        ROOT / "scripts",
    ):
        if not directory.is_dir():
            continue
        for candidate in sorted(directory.rglob("*.test.sh")):
            try:
                text = candidate.read_text(errors="replace")
            except OSError:
                continue
            if gate in text or path.name in text:
                return candidate
    return sibling


def baseline_pairs() -> set[tuple[str, str]]:
    pairs: set[tuple[str, str]] = set()
    if not BASELINE.is_file():
        return pairs
    for line in BASELINE.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) == 2:
            pairs.add((parts[0], parts[1]))
    return pairs


def main() -> int:
    try:
        text = WORKFLOW.read_text()
    except OSError as e:
        print(f"must-green red cases: ci.yml unreadable ({e}); not judged", file=sys.stderr)
        return 3
    gates = gates_from_workflow(text)
    if not gates:
        print(
            "must-green red cases: no gate parsed out of ci.yml; the pattern is stale, "
            "not the tree clean",
            file=sys.stderr,
        )
        return 3

    baseline = baseline_pairs()
    gaps: list[tuple[str, str, str]] = []
    for gate in gates:
        test = test_of(gate)
        if not test.is_file():
            gaps.append((gate, "no-test", str(test.relative_to(ROOT))))
            continue
        if not RED_CASE_RE.search(test.read_text(errors="replace")):
            gaps.append((gate, "no-red-case", f"# red-case: <what it breaks> in {test.relative_to(ROOT)}"))

    new = [g for g in gaps if (g[0], g[1]) not in baseline]
    retired = sorted(b for b in baseline if b not in {(g[0], g[1]) for g in gaps})

    for gate, kind, where in gaps:
        marker = "" if (gate, kind) not in baseline else " (baselined)"
        print(f"GAP {kind} {gate}: {where}{marker}")
    for gate, kind in retired:
        print(f"BASELINE-STALE {kind} {gate}: 门槛已经满足了，删掉这一行让棘轮落下来")

    if new:
        print(
            "must-green red cases: "
            f"{len(new)} 道门的红反例没有声明（上面不带 (baselined) 的那些）",
            file=sys.stderr,
        )
        return 1
    if retired:
        print(
            "must-green red cases: 棘轮没落下来——基线里有已经满足的条目（见 BASELINE-STALE）",
            file=sys.stderr,
        )
        return 1
    print(f"must-green red cases: OK ({len(gates)} gates, {len(baseline)} baselined)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
