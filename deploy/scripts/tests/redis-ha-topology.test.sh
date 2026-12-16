#!/usr/bin/env bash
# lane: static
# A31/A45: Redis primary + replica + 3 Sentinels are rendered from the typed
# renderer, not a hand-written static manifest. The replica has a stable
# StatefulSet identity, its own VCT claim, and required anti-affinity off the
# primary node; Sentinel follows redis-0's IP without undoing a failover.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"

test ! -e "${repo}/deploy/redis-ha/redis-ha.yaml" || {
    echo "FAIL: deploy/redis-ha static manifest is back; Redis HA is renderer-owned" >&2
    exit 1
}

python3 -I - "${repo}" <<'PY'
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
renderer = (repo / "crates/cogneva/src/render/redis.rs").read_text()
wiring = (repo / "crates/cogneva/src/render/mod.rs").read_text()
bootstrap = (repo / "crates/bootstrap/src/main.rs").read_text()

for needle in (
    "pub fn replica_backend",
    "pub fn sentinel",
    "--masterauth \\\"$REDIS_PASSWORD\\\"",
    "replica-announce-ip",
    "redis-0.last-ip",
    "primary_identity=0",
    "sentinel monitor cogneva-master",
    "SENTINEL_REPLICAS",
):
    if needle not in renderer:
        sys.exit(f"renderer redis.rs is missing {needle!r}")

for needle in (
    "redis::replica_backend(inputs)",
    "redis::sentinel(inputs)",
    "redis-replica",
    "app.kubernetes.io/name\": \"redis\"",
):
    if needle not in wiring:
        sys.exit(f"renderer mod.rs is missing {needle!r}")

if "deploy/redis-ha" in bootstrap:
    sys.exit("bootstrap still applies the static deploy/redis-ha manifest")

print("PASS: Redis replica and Sentinels are rendered from the typed renderer")
PY
