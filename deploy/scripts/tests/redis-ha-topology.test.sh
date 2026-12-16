#!/usr/bin/env bash
# lane: static
# A31: the replica must be a stable member, and a demoted primary must still be
# able to follow the newly promoted master. Those are two different failure
# modes: a Deployment replica has no name to rediscover, and a primary without
# `--masterauth` cannot authenticate after Sentinel demotes it.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"

python3 -I - "${repo}" <<'PY'
import pathlib
import sys

try:
    import yaml
except ImportError:
    print("needs python3 with the yaml module (apt install python3-yaml)", file=sys.stderr)
    sys.exit(2)

repo = pathlib.Path(sys.argv[1])
ha_path = repo / "deploy" / "redis-ha" / "redis-ha.yaml"
static_path = repo / "deploy" / "k3s" / "redis-deployment.yaml"
renderer_path = repo / "crates" / "cogneva" / "src" / "render" / "redis.rs"

docs = [d for d in yaml.safe_load_all(ha_path.read_text()) if isinstance(d, dict)]


def objects(kind, name):
    return [
        d
        for d in docs
        if d.get("kind") == kind and (d.get("metadata") or {}).get("name") == name
    ]


def command_of(container):
    parts = list(container.get("command") or []) + list(container.get("args") or [])
    return " ".join(str(part) for part in parts)


replicas = objects("StatefulSet", "redis-replica")
if len(replicas) != 1:
    sys.exit(f"expected one StatefulSet/redis-replica, found {len(replicas)}")
sts = replicas[0]
if sts.get("spec", {}).get("serviceName") != "redis-replica":
    sys.exit("StatefulSet/redis-replica must use its headless Service as serviceName")
pod = sts["spec"]["template"]["spec"]
redis = next(c for c in pod["containers"] if c.get("name") == "redis")
command = command_of(redis)
for needle in (
    '--requirepass "$REDIS_PASSWORD"',
    '--masterauth "$REDIS_PASSWORD"',
    "--replicaof redis.cogneva.svc.cluster.local 6379",
    '--replica-announce-ip "$POD_NAME.redis-replica.cogneva.svc.cluster.local"',
    "--replica-announce-port 6379",
):
    if needle not in command:
        sys.exit(f"replica command is missing {needle!r}: {command}")
if not any(
    e.get("name") == "POD_NAME"
    and e.get("valueFrom", {}).get("fieldRef", {}).get("fieldPath") == "metadata.name"
    for e in redis.get("env", [])
):
    sys.exit("replica must expose the StatefulSet Pod name as POD_NAME")

services = objects("Service", "redis-replica")
if len(services) != 1:
    sys.exit(f"expected one Service/redis-replica, found {len(services)}")
service = services[0]["spec"]
if service.get("clusterIP") != "None" or service.get("publishNotReadyAddresses") is not True:
    sys.exit("Service/redis-replica must be headless and publish not-ready addresses")
if (service.get("selector") or {}).get("app") != "redis-replica":
    sys.exit("Service/redis-replica must select app=redis-replica")

if objects("Deployment", "redis-replica"):
    sys.exit("Deployment/redis-replica still exists; it has no stable member name")

if objects("PersistentVolumeClaim", "redis-replica-data"):
    sys.exit("redis-replica-data is a static PVC; the member's claim must be a volumeClaimTemplate")
claim_templates = sts.get("spec", {}).get("volumeClaimTemplates") or []
if not claim_templates:
    sys.exit("StatefulSet/redis-replica needs a volumeClaimTemplate so its volume follows its node")
anti = (
    pod.get("affinity", {})
    .get("podAntiAffinity", {})
    .get("requiredDuringSchedulingIgnoredDuringExecution", [])
)
if not any(
    (term.get("labelSelector", {}).get("matchLabels") or {}).get("app.kubernetes.io/name") == "redis"
    for term in anti
):
    sys.exit("replica must be required to run on a different node than the redis primary")

sentinels = objects("Deployment", "redis-sentinel")
if len(sentinels) != 1 or sentinels[0].get("spec", {}).get("replicas") != 3:
    sys.exit("A31 needs three Sentinel replicas")
sentinel_command = command_of(sentinels[0]["spec"]["template"]["spec"]["containers"][0])
for needle in (
    "sentinel resolve-hostnames yes",
    "sentinel announce-hostnames yes",
    "sentinel monitor cogneva-master redis-0.redis.cogneva.svc.cluster.local 6379 2",
    "sentinel auth-pass cogneva-master $REDIS_PASSWORD",
    "redis-0.last-ip",
    "primary_identity=0",
    'redis-0.redis.cogneva.svc.cluster.local) primary_identity=1',
):
    if needle not in sentinel_command:
        sys.exit(f"sentinel config is missing {needle!r}")

for label, path, pod_marker, announce_marker, port_marker in (
    ("static manifest", static_path, "name: POD_NAME", "POD_NAME.redis.cogneva.svc.cluster.local", "--replica-announce-port 6379"),
    ("renderer", renderer_path, 'field_env("POD_NAME")', "POD_NAME.redis.{}.{CLUSTER_DOMAIN}", "--replica-announce-port {REDIS_PORT}"),
):
    text = path.read_text()
    if '--masterauth "$REDIS_PASSWORD"' not in text and '--masterauth \\"$REDIS_PASSWORD\\"' not in text:
        sys.exit(f"{label} must keep --masterauth on the primary so it can serve as a replica after failover")
    for needle in (announce_marker, port_marker):
        if needle not in text:
            sys.exit(f"{label} must give the primary a stable name after a demotion: missing {needle!r}")
    if pod_marker not in text:
        sys.exit(f"{label} must expose the StatefulSet Pod name as POD_NAME")
    if pod_marker == "name: POD_NAME" and "fieldPath: metadata.name" not in text:
        sys.exit(f"{label} must bind POD_NAME to metadata.name")

print("PASS: Redis replica has a stable StatefulSet identity and both roles can rejoin")
PY
