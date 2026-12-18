#!/usr/bin/env bash
# Propagate `prompts/*.yaml` into every carrier that ships them.
#
# The prompt text is authored once under `prompts/`; the renderer's fixed
# content assets under `deploy/assets/files/` are the only delivery copies.
# Rendered manifests (ConfigMaps included, byte-identical prompt bodies) are
# generated on demand from those assets and never committed.
#
# So this script owns the asset copies: `--check` fails when an asset is not
# byte-identical to its source, and the gate runs it in that mode.
#
#   sync-prompts.sh            write the carriers from the sources
#   sync-prompts.sh --check    report drift, exit 1, write nothing
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../.." && pwd)"

mode="write"
case "${1:-}" in
  --check) mode="check" ;;
  "") ;;
  *)
    echo "usage: $(basename "$0") [--check]" >&2
    exit 2
    ;;
esac

python3 - "${repo}" "${mode}" <<'PY'
import pathlib
import re
import sys

repo = pathlib.Path(sys.argv[1])
check_only = sys.argv[2] == "check"

src_dir = repo / "prompts"
asset_dir = repo / "deploy/assets/files"

sources = sorted(p for p in src_dir.glob("*.yaml") if p.is_file())
if not sources:
    sys.exit("sync-prompts: no prompt sources under prompts/*.yaml")

# The fixed content assets carry the prompt bodies under their delivery names.
asset_names = {
    "default.yaml": "prompts-default.yaml",
    "system_prompts.yaml": "prompts-system.yaml",
}
helm_copy = {name: asset_dir / asset for name, asset in asset_names.items()}

missing = [p.name for p in sources if p.name not in helm_copy]
if missing:
    sys.exit(
        "sync-prompts: no delivery asset name for " + ", ".join(missing)
    )

drift = []


def apply(path: pathlib.Path, wanted: str) -> None:
    if path.read_text() == wanted:
        return
    if check_only:
        drift.append(path)
        return
    path.write_text(wanted)


# The renderer reads its fixed prompt assets straight off disk.
for src in sources:
    apply(helm_copy[src.name], src.read_text())

if drift:
    print("sync-prompts: carriers are not byte-identical to their sources:", file=sys.stderr)
    for path in drift:
        print(f"  {path.relative_to(repo)}", file=sys.stderr)
    print("run deploy/scripts/sync-prompts.sh and commit the result", file=sys.stderr)
    sys.exit(1)

print(f"sync-prompts: {len(sources)} source(s) in step with every carrier")
PY
