#!/usr/bin/env python3
"""Project `deploy/helm/cogneva/values.yaml` from named sources.

The chart's values are not a place to keep numbers: every leaf has to come from
something that can be read again, either a published reading (`derived`) or a
protocol/address/structure convention (`fixed`) that names what fixes it. This
script is where those sources live. A leaf with no rule is an error, not a
default -- an unmapped leaf is the hand-filled number this exists to remove.

Sources
-------
- `fixed(value, convention, consumer)`: the value is fixed by something other
  than a person's choice -- a port the Service and the container both name, a
  namespace the manifests live in, a key the chart's templates read.
- `const(path, file, name)`: the value is a Rust constant; the script reads it
  out of `file` so the chart cannot drift from the code that uses it.
- `fragment(path, file, key)`: the value comes from a generated fragment (e.g.
  the resource-governance projector's output), never from a hand edit.

Usage
-----
  python3 project-values.py [--check | --write FILE]

`--check` exits 2 and names every leaf without a rule, 1 when the projection
differs from the file, 0 when they are identical. `--write` replaces the file.
"""

import argparse
import re
import sys
from pathlib import Path

try:
    import yaml
except ImportError:  # pragma: no cover - same dependency as render-deploy.sh
    sys.exit("python3-yaml is required (same dependency as render-deploy.sh)")


FIXED = "fixed"
CONST = "const"
FRAGMENT = "fragment"
SAME = "same"


def fixed(value, convention, consumer):
    return (FIXED, value, convention, consumer)


def const(path, name):
    return (CONST, path, name)


def fragment(path, key):
    return (FRAGMENT, path, key)


def same_as(path):
    return (SAME, path)


# path -> rule. The order written here is the order emitted.
RULES = {
    "global.namespace": fixed(
        "cogneva",
        "K8s namespace convention",
        "every template's metadata.namespace",
    ),
    "gateway.httpPort": fixed(
        "8080",
        "container/Service port contract",
        "templates/service.yaml and the process's COGNEVA_HTTP_PORT",
    ),
    "gateway.wsPort": fixed(
        "8081",
        "container/Service port contract",
        "templates/service.yaml and the process's COGNEVA_WS_PORT",
    ),
    "gateway.internalPort": fixed(
        "8085",
        "container/Service port contract",
        "templates/service.yaml and the process's COGNEVA_INTERNAL_PORT",
    ),
    "gateway.metricsPort": fixed(
        "9090",
        "container/Service port contract",
        "templates/service.yaml and the process's COGNEVA_METRICS_PORT",
    ),
    "gateway.webhookPort": fixed(
        "9091",
        "container/Service port contract",
        "templates/service.yaml and the process's COGNEVA_WEBHOOK_PORT",
    ),
    "securityGateway.egressProxyPort": fixed(
        "8080",
        "container/Service port contract",
        "templates/security-gateway-*.yaml and the proxy's own listener",
    ),
    "securityGateway.llmProxyPort": fixed(
        "8081",
        "container/Service port contract",
        "templates/security-gateway-*.yaml and the proxy's own listener",
    ),
    "securityGateway.webhookPort": fixed(
        "8082",
        "container/Service port contract",
        "templates/security-gateway-*.yaml and the proxy's own listener",
    ),
    "securityGateway.auditedLlmPort": fixed(
        "8083",
        "container/Service port contract",
        "templates/security-gateway-*.yaml and the proxy's own listener",
    ),
    "securityGateway.metricsPort": fixed(
        "9090",
        "container/Service port contract",
        "templates/security-gateway-*.yaml and the proxy's own listener",
    ),
    "storage.localRetainClass.create": fixed(
        True,
        "k3s profile baseline: the Retain class is created there",
        "templates/storage-class.yaml; the standard-K8s profile sets it false",
    ),
    "storage.localRetainClass.name": fixed(
        "cogneva-local-retain",
        "Rancher local-path StorageClass naming",
        "templates/storage-class.yaml and every retained claim",
    ),
    "storage.localRetainClass.provisioner": fixed(
        "rancher.io/local-path",
        "Rancher local-path provisioner identity",
        "templates/storage-class.yaml",
    ),
    "storage.evolution": fixed(
        "local-path",
        "K3s default StorageClass name",
        "templates/evolution-pvc.yaml",
    ),
    # The retained class a claim names is the class this chart creates, not a
    # second decision: one rename must move both or the claim points nowhere.
    "storage.retain": same_as("storage.localRetainClass.name"),
    # Every backend port is its own protocol's default: the image listens there
    # unless configured otherwise, so the value is fixed by the protocol, not
    # chosen by a deployment.
    "backends.postgres.port": fixed(
        "5432", "PostgreSQL server default port", "templates/backends/postgres.yaml URLs"
    ),
    "backends.postgres.exporterPort": fixed(
        "9187",
        "postgres-exporter's default listen port",
        "templates/backends/postgres.yaml",
    ),
    "backends.redis.port": fixed(
        "6379", "Redis server default port", "templates/backends/redis.yaml URLs"
    ),
    "backends.redis.aofReportExporter.port": fixed(
        "9100",
        "node-exporter's default listen port",
        "templates/backends/redis.yaml",
    ),
    "backends.qdrant.port": fixed(
        "6333", "Qdrant REST default port", "templates/backends/qdrant.yaml URLs"
    ),
    "backends.qdrant.grpcPort": fixed(
        "6334", "Qdrant gRPC default port", "templates/backends/qdrant.yaml URLs"
    ),
    "backends.nats.port": fixed(
        "4222", "NATS client default port", "templates/backends/nats.yaml URLs"
    ),
    "backends.nats.monitorPort": fixed(
        "8222", "NATS monitoring default port", "templates/backends/nats.yaml"
    ),
    "backends.meilisearch.port": fixed(
        "7700", "Meilisearch default port", "templates/backends/meilisearch.yaml URLs"
    ),
    "backends.seaweedfs.masterPort": fixed(
        "9333", "SeaweedFS master default port", "templates/backends/seaweedfs.yaml"
    ),
    "backends.seaweedfs.volumePort": fixed(
        "8080", "Seaweedfs volume default port", "templates/backends/seaweedfs.yaml"
    ),
    "backends.seaweedfs.filerPort": fixed(
        "8888", "SeaweedFS filer default port", "templates/backends/seaweedfs.yaml"
    ),
    "backends.seaweedfs.s3Port": fixed(
        "8333", "SeaweedFS S3 gateway default port", "templates/backends/seaweedfs.yaml"
    ),
    # In-cluster observability addresses: the backend Services live in the
    # `monitoring` namespace, which is this deployment topology's convention.
    "observability.metricsPath": fixed(
        "/metrics", "Prometheus scrape-path protocol", "templates/servicemonitor.yaml"
    ),
    "observability.loki.endpoint": fixed(
        "http://loki.monitoring.svc.cluster.local:3100",
        "Loki Service DNS in the monitoring namespace",
        "the gateway's log shipping",
    ),
    "observability.grafana.baseUrl": fixed(
        "", "not wired: empty means no Grafana endpoint is configured", "templates"
    ),
    "observability.clickhouse.enabled": fixed(
        True, "compose topology: this deployment ships events to ClickHouse", "templates"
    ),
    "observability.clickhouse.baseUrl": fixed(
        "http://clickhouse.monitoring.svc.cluster.local:8123",
        "ClickHouse HTTP Service DNS in the monitoring namespace",
        "the gateway's event shipping",
    ),
    "observability.clickhouse.database": fixed(
        "cogneva", "ClickHouse database name convention", "the event schema"
    ),
    "observability.clickhouse.table": fixed(
        "llm_events", "ClickHouse table name convention", "the event schema"
    ),
    "gitIdentity.repo": fixed(
        "hcipengm/cogneva",
        "the platform's own repository identity",
        "the git mirror's baseline repo"
    ),
    "image.repository": fixed(
        "localhost:30500/cogneva",
        "the in-cluster registry Service address (localhost:30500 node port)",
        "templates/*.yaml image:",
    ),
    "image.pullPolicy": fixed(
        "Always",
        "in-cluster registry policy: the same tag is re-pushed per revision",
        "templates/*.yaml imagePullPolicy",
    ),
    "modelWeights.hostPath": fixed(
        "/srv/cogneva/models/fastembed",
        "host filesystem layout: the model cache lives on the node's srv volume",
        "templates/model-weights.yaml",
    ),
    "backup.offsiteHostPath": fixed(
        "/var/lib/cogneva-offsite",
        "host filesystem layout for the offsite backup directory",
        "templates/backup.yaml",
    ),
    "backup.offsiteStateHostPath": fixed(
        "/var/lib/cogneva-backup-offsite",
        "host filesystem layout for the offsite state directory",
        "templates/backup.yaml",
    ),
    "backup.packageKeySecret.key": fixed(
        "package-key",
        "Secret key-name convention for the package encryption key",
        "templates/backup.yaml",
    ),
    "secrets.create": fixed(
        True, "chart structure: the Secret object is created from these keys", "templates/secrets.yaml",
    ),
    "secrets.pgPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.appPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.backupPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.testPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.redisPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.webhookInternal": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.jwtSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.evolutionJwtSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.instanceFingerprint": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.adminPassword": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.meiliMasterKey": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.s3AccessKey": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.s3SecretKey": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.llmUpstreams": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.llmPoolMinHealthy": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.githubToken": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.giteeToken": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.githubWebhookSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.giteeWebhookToken": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.giteeOauthClientSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.githubOauthClientSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.notificationDingtalkSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    "secrets.notificationFeishuSecret": fixed(
        "", "credentials are supplied out of band; empty is not a default", "templates/secrets.yaml",
    ),
    # Host filesystem and Service layout of this deployment: paths and ports
    # name places, they are not quantities.
    "claimStore.hostPath": fixed(
        "/var/lib/rancher/k3s/storage",
        "k3s local-path storage root on the node",
        "templates/host-claim-store.yaml",
    ),
    "claimStore.mountPath": fixed(
        "/host/storage", "container mount layout of the k3s storage root", "templates/host-claim-store.yaml"
    ),
    "claimStore.imageStoreHostPath": fixed(
        "/var/lib/rancher/k3s/agent/containerd",
        "k3s containerd content root on the node",
        "templates/host-claim-store.yaml",
    ),
    "claimStore.imageStoreMountPath": fixed(
        "/host/containerd", "container mount layout of the containerd root", "templates/host-claim-store.yaml"
    ),
    "claimStore.port": fixed(
        "9100", "the claim store's metrics listener port", "templates/host-claim-store.yaml"
    ),
    "claimStore.extraImageStores": fixed(
        [
            {"name": "podman", "hostPath": "/var/lib/containers", "mountPath": "/host/podman"},
            {"name": "buildah", "hostPath": "/var/lib/cogneva-buildah", "mountPath": "/host/buildah"},
        ],
        "host image-store layout: the two extra stores this host runs",
        "templates/host-claim-store.yaml",
    ),
    "hostLedger.enabled": fixed(
        True, "compose topology: the host cgroup ledger runs on every node", "templates/host-ledger.yaml"
    ),
    "hostLedger.hostPath": fixed(
        "/sys/fs/cgroup", "Linux cgroup filesystem location", "templates/host-ledger.yaml"
    ),
    "hostLedger.mountPath": fixed(
        "/host/cgroup", "container mount layout of the cgroup filesystem", "templates/host-ledger.yaml"
    ),
    "hostLedger.port": fixed(
        "9100", "the host ledger's metrics listener port", "templates/host-ledger.yaml"
    ),
    "hostDocuments.mountPath": fixed(
        "/opt/cogneva/host-docs", "host documents directory layout", "templates/host-documents.yaml"
    ),
    "hostDocuments.journalDir": fixed(
        "/opt/cogneva/sandbox/host-docs-journal",
        "sandbox journal directory layout",
        "templates/host-documents.yaml",
    ),
    "hostDocuments.classifyRules": fixed(
        "", "empty: no extra classification rules are configured", "templates/host-documents.yaml"
    ),
    "clusterRegistry.enabled": fixed(
        True, "compose topology: the in-cluster registry is part of the deployment", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.image": fixed(
        "registry:2", "the registry image the deployment pins", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.port": fixed(
        "5000", "registry:2's default listen port", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.nodePort": fixed(
        "30500", "the node port this deployment publishes the registry on", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.claimName": fixed(
        "cogneva-registry-pvc", "PVC name for the registry's storage", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.rootDir": fixed(
        "/var/lib/registry", "registry:2's default data directory", "templates/cluster-registry.yaml"
    ),
    "clusterRegistry.walkerPort": fixed(
        "9100", "the registry walker's metrics listener port", "templates/cluster-registry.yaml"
    ),
    "ingress.enabled": fixed(
        True, "compose topology: an ingress fronts the gateway", "templates/ingress.yaml"
    ),
    "ingress.className": fixed(
        "nginx", "the ingress controller this deployment runs", "templates/ingress.yaml"
    ),
    "ingress.host": fixed(
        "", "empty: the ingress answers on every host the operator points at it", "templates/ingress.yaml"
    ),
    "placement.stateful.tolerations": fixed(
        [], "no toleration is required: workloads run on schedulable nodes", "templates/placement"
    ),
    "placement.stateless.tolerations": fixed(
        [], "no toleration is required: workloads run on schedulable nodes", "templates/placement"
    ),
    "alertmanager.webhookUrl": fixed(
        "", "not configured: the operator supplies a webhook target", "templates/alertmanager",
    ),
    "alertmanager.email.recipients": fixed(
        "", "not configured: the operator supplies recipients", "templates/alertmanager",
    ),
    "alertmanager.email.smtpHost": fixed(
        "", "not configured: the operator supplies the relay", "templates/alertmanager",
    ),
    "alertmanager.email.smtpPort": fixed(
        "587", "SMTP submission protocol port", "templates/alertmanager",
    ),
    "alertmanager.email.smtpUsername": fixed(
        "", "not configured: the operator supplies the relay account", "templates/alertmanager",
    ),
    "alertmanager.email.fromAddress": fixed(
        "alerts@cogneva.local", "the deployment's local sender identity", "templates/alertmanager",
    ),
    "alertmanager.email.useTls": fixed(
        True, "SMTP submission requires STARTTLS on port 587", "templates/alertmanager",
    ),
    "alertmanager.email.subjectTemplate": fixed(
        "", "empty: the alert's own summary is the subject", "templates/alertmanager",
    ),
    "alertmanager.slack.webhookUrl": fixed(
        "", "not configured: the operator supplies a webhook target", "templates/alertmanager",
    ),
    "alertmanager.slack.channel": fixed(
        "", "not configured: the webhook's own default channel", "templates/alertmanager",
    ),
    "evolution.gitRemote.mode": fixed(
        "pvc", "compose topology: the git remote lives on a PVC", "templates/evolution.yaml",
    ),
    "evolution.gitRemote.hostPath": fixed(
        "/var/lib/cogneva-data/git-remote",
        "host data-directory layout for the git remote",
        "templates/evolution.yaml",
    ),
    "evolution.gitRemote.seedUrls": fixed(
        ["https://github.com/hcipengm/cogneva.git", "https://gitee.com/hcipengm/cogneva.git"],
        "the platform's own two remotes",
        "templates/evolution.yaml",
    ),
    "evolution.workspaces.root": fixed(
        "/opt/cogneva/sandbox/workspaces",
        "sandbox workspace directory layout",
        "templates/evolution.yaml",
    ),
    "evolution.workspaces.targetDir": fixed(
        "/opt/cogneva/sandbox/src/target",
        "sandbox target directory layout",
        "templates/evolution.yaml",
    ),
    "evolution.buildGate.hostPath": fixed(
        "/var/lib/cogneva-build-gate",
        "host build-gate directory layout",
        "templates/evolution.yaml",
    ),
    "evolution.buildGate.lockDir": fixed(
        "/var/lib/cogneva-build-gate",
        "the build gate's lock directory layout",
        "templates/evolution.yaml",
    ),
    "gitops.kubectlBin.hostPath": fixed(
        "/usr/local/bin/k3s", "k3s installs its kubectl at this path", "templates/gitops.yaml",
    ),
    "gitops.helmBin.hostPath": fixed(
        "/usr/local/bin/helm", "the host's helm binary path", "templates/gitops.yaml",
    ),
    "mainlineDeployer.manifestDir": fixed(
        "deploy/k3s", "the static-manifest directory this repo carries", "templates/mainline-deployer.yaml",
    ),
    "mainlineDeployer.observabilityStack.manifestDir": fixed(
        "deploy/k3s/observability/manifests",
        "the observability manifests directory this repo carries",
        "templates/mainline-deployer.yaml",
    ),
    "mainlineDeployer.observabilityStack.namespace": fixed(
        "monitoring", "the cluster's monitoring namespace convention", "templates/mainline-deployer.yaml",
    ),
}

CONST_RE = re.compile(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?const\s+([A-Za-z0-9_]+)\s*:\s*[^=]+=\s*([^;]+);", re.M)


def read_const(path, name):
    text = Path(path).read_text()
    match = next((m for m in CONST_RE.finditer(text) if m.group(1) == name), None)
    if not match:
        raise SystemExit(f"{path}: no `const {name}` to project from")
    raw = match.group(2).strip()
    # Only literals this script can state without guessing: a string or number.
    if raw.startswith('"') and raw.endswith('"'):
        return raw[1:-1]
    if re.fullmatch(r"-?\d+", raw):
        return int(raw)
    raise SystemExit(f"{path}: `const {name}` is not a literal this projector can read: {raw}")


def value_of(rule):
    kind = rule[0]
    if kind == FIXED:
        return rule[1]
    if kind == CONST:
        return read_const(rule[1], rule[2])
    if kind == FRAGMENT:
        data = yaml.safe_load(Path(rule[1]).read_text())
        return data[rule[2]]
    if kind == SAME:
        return value_of(RULES[rule[1]])
    raise SystemExit(f"unknown rule kind {kind}")


def source_line(rule):
    if rule[0] == FIXED:
        return f"# fixed: {rule[2]} — {rule[3]}"
    if rule[0] == CONST:
        return f"# derived: const {rule[2]} in {rule[1]}"
    if rule[0] == SAME:
        return f"# derived: {rule[1]}"
    return f"# derived: {rule[1]}:{rule[2]}"


def build_tree():
    tree = {}
    for path, rule in RULES.items():
        node = tree
        parts = path.split(".")
        for part in parts[:-1]:
            node = node.setdefault(part, {})
        node[parts[-1]] = (value_of(rule), source_line(rule))
    return tree


def render(node, indent=0):
    out = []
    for key, value in node.items():
        pad = " " * indent
        if isinstance(value, dict):
            out.append(f"{pad}{key}:")
            out.extend(render(value, indent + 2))
        else:
            scalar, comment = value
            out.append(f"{pad}{comment}")
            if isinstance(scalar, bool):
                shown = "true" if scalar else "false"
            elif isinstance(scalar, str):
                shown = f'"{scalar}"'
            else:
                shown = str(scalar)
            out.append(f"{pad}{key}: {shown}")
    return out


def unmapped(values_path):
    """Leaves in the hand-written file that no rule covers."""
    data = yaml.safe_load(Path(values_path).read_text()) or {}
    seen = []

    def walk(node, prefix):
        for key, value in node.items():
            path = f"{prefix}.{key}" if prefix else key
            if isinstance(value, dict):
                walk(value, path)
            elif value is not None or path not in RULES:
                seen.append(path)

    walk(data, "")
    return [path for path in seen if path not in RULES]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--values", default="deploy/helm/cogneva/values.yaml")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--write")
    parser.add_argument(
        "--sources",
        action="store_true",
        help="print `<path>\t<kind>` for every leaf the projector sources",
    )
    args = parser.parse_args()

    if args.sources:
        for path, rule in RULES.items():
            print(f"{path}\t{rule[0]}")
        return 0

    missing = unmapped(args.values)
    if missing:
        print(
            f"{len(missing)} leaf/leaves have no source; the projection refuses to "
            "invent one:"
        )
        for path in missing[:40]:
            print(f"  {path}")
        return 2

    projected = "\n".join(render(build_tree())) + "\n"
    if args.check:
        actual = Path(args.values).read_text()
        if actual != projected:
            print(f"{args.values} is not the projection; regenerate it")
            return 1
        return 0
    if args.write:
        Path(args.write).write_text(projected)
        return 0
    print(projected)
    return 0


if __name__ == "__main__":
    sys.exit(main())
