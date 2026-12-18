#!/usr/bin/env bash
# Prompt delivery has one source: `prompts/*.yaml`. The renderer and bootstrap
# embed those files directly into the generated `cogneva-prompts` ConfigMap, so
# there is no second delivery copy under deploy/ to keep in sync.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "${repo}" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
sources = sorted(p for p in (repo / "prompts").glob("*.yaml") if p.is_file())
if not sources:
    sys.exit("sync-prompts: no prompt sources under prompts/*.yaml")
print(f"sync-prompts: {len(sources)} prompt source file(s); renderer reads prompts/ directly")
PY
