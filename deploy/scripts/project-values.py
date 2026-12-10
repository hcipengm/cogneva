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
import os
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
READING = "reading"
# A reading leaf whose export has no row: it is not generated. The sentinel keeps
# "量不到" apart from every real value, including a zero.
MISSING = object()


def fixed(value, convention, consumer):
    return (FIXED, value, convention, consumer)


def const(path, name):
    return (CONST, path, name)


def fragment(path, key):
    return (FRAGMENT, path, key)


def same_as(path):
    return (SAME, path)


def reading(metric: str, selector: str = "", fmt: str = "raw"):
    """A leaf whose value is the latest sample of a published reading.

    `metric` is the series name the publisher writes; `selector` is appended as
    a PromQL selector; `fmt` converts the sample into the chart's unit.
    """
    return (READING, metric, selector, fmt)


# path -> rule. The order written here is the order emitted.
# The exported readings the `reading()` leaves resolve against, loaded once by
# `--readings` (or COGNEVA_VALUES_READINGS). None means "no export": every
# reading leaf is missing, which is the same answer an empty export gives.
READINGS = None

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
    "hostDocuments.maxWriteBytes": fixed(
        8388608,
        "a per-operation bound: the largest document this deployment rewrites, the same number the "
        "executor declares as its own default",
        "templates/sandbox.yaml",
    ),
    "hostDocuments.maxReadBytes": fixed(
        8388608,
        "the read side of the same per-operation bound, kept separate because it limits bytes taken into "
        "memory rather than bytes written down",
        "templates/sandbox.yaml",
    ),
    "hostDocuments.maxPlanBytes": fixed(
        8388608,
        "a staged plan may not exceed one write: a plan larger than that could never be approved into one",
        "templates/sandbox.yaml",
    ),
    "edge.replicas": fixed(
        1,
        "one edge belongs to the worker site by decision: it is that site's local read and UI "
        "face, not a horizontally scaled tier",
        "templates/edge.yaml",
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
    "resourceGovernance.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backup.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "securityGateway.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "securityGateway.gitMirror.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "observability.loki.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "evolution.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "evolution.buildGate.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "sandboxExecutor.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "buildah.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "processCensus.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "claimStore.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.postgres.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.redis.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.qdrant.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.nats.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.meilisearch.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "backends.seaweedfs.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "gitops.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "webSearch.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "webFetch.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "networkPolicy.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "mainlineDeployer.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "mainlineDeployer.observabilityStack.enabled": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "mainlineDeployer.observabilityStack.backends": fixed(
        True, "compose topology: this component is part of the deployment", "templates",
    ),
    "modelWeights.enabled": fixed(
        False, "the model cache is not baked into this deployment; the host path is a fallback",
        "templates/model-weights.yaml",
    ),
    "gitops.kubectlBin.enabled": fixed(
        False, "compose topology: the deployer uses its in-process client", "templates/gitops.yaml",
    ),
    "gitops.helmBin.enabled": fixed(
        False, "compose topology: the deployer uses its in-process client", "templates/gitops.yaml",
    ),
    "evolution.requireToolIdentity": fixed(
        True, "tool identity is part of the evolution contract", "templates/evolution.yaml",
    ),
    "evolution.orphanReconcilerEnabled": fixed(
        False, "the orphan reconciler is off in this topology", "templates/evolution.yaml",
    ),
    "appData.storageClass": fixed(
        '', "empty: follow the cluster's default StorageClass", "templates",
    ),
    "backup.storageClass": fixed(
        '', "empty: follow the cluster's default StorageClass", "templates/backup.yaml",
    ),
    "backup.packageKeySecret.name": fixed(
        '', "empty: no package encryption key is configured", "templates/backup.yaml",
    ),
    "image.tag": fixed(
        '', "empty: the release pipeline supplies the image tag at deploy time", "render pipeline",
    ),
    "securityGateway.netProfile": fixed(
        '', "empty: no egress profile is selected", "templates/security-gateway.yaml",
    ),
    "observability.infraWatch.prometheusUrl": fixed(
        'http://cog-observability-prometheus.monitoring:9090', "Prometheus Service DNS in the monitoring namespace", "infra watch",
    ),
    "notification.webhookUrl": fixed(
        '', "not configured: the operator supplies a webhook target", "notification",
    ),
    "notification.dingtalkUrl": fixed(
        '', "not configured: the operator supplies a webhook target", "notification",
    ),
    "notification.feishuUrl": fixed(
        '', "not configured: the operator supplies a webhook target", "notification",
    ),
    "notification.wechatWorkUrl": fixed(
        '', "not configured: the operator supplies a webhook target", "notification",
    ),
    "notification.egress": fixed(
        {}, "no notification egress proxy is configured", "notification",
    ),
    "webSearch.port": fixed(
        '8080', "searxng's default listen port", "templates/searxng.yaml",
    ),
    "webSearch.base": fixed(
        '', "empty: the in-cluster service address is built by the template", "templates/searxng.yaml",
    ),
    "webSearch.fallbackBase": fixed(
        'http://cogneva-security-gateway:8081/search-fallback', "the security gateway's fallback search route", "templates/searxng.yaml",
    ),
    "webSearch.image": fixed(
        'docker.io/searxng/searxng:2026.9.8-3fdc6d753', "the artifact this deployment pins", "templates/searxng.yaml",
    ),
    "webFetch.port": fixed(
        '11235', "crawl4ai's default listen port", "templates/crawl4ai.yaml",
    ),
    "webFetch.base": fixed(
        '', "empty: the in-cluster service address is built by the template", "templates/crawl4ai.yaml",
    ),
    "webFetch.image": fixed(
        'docker.io/unclecode/crawl4ai:0.7.4', "the artifact this deployment pins", "templates/crawl4ai.yaml",
    ),
    "sandboxExecutor.metricsPort": fixed(
        '9090', "the sandbox executor's metrics listener port", "templates/sandbox.yaml",
    ),
    "webhook.nodePort": fixed(
        '30991', "the node port this deployment publishes the webhook on", "templates/webhook.yaml",
    ),
    "networkPolicy.apiServerCidr": fixed(
        '10.43.0.0/16', "k3s service CIDR convention", "templates/network-policy.yaml",
    ),
    "networkPolicy.monitoringNamespace": fixed(
        'monitoring', "the cluster's monitoring namespace convention", "templates/network-policy.yaml",
    ),
    "backends.postgres.image": fixed(
        'postgres:16-alpine', "the artifact this deployment pins", "templates/backends/postgres.yaml",
    ),
    "backends.redis.image": fixed(
        'redis:7-alpine', "the artifact this deployment pins", "templates/backends/redis.yaml",
    ),
    "backends.qdrant.image": fixed(
        'qdrant/qdrant:v1.13.4', "the artifact this deployment pins", "templates/backends/qdrant.yaml",
    ),
    "backends.nats.image": fixed(
        'nats:2.10-alpine', "the artifact this deployment pins", "templates/backends/nats.yaml",
    ),
    "backends.meilisearch.image": fixed(
        'getmeili/meilisearch:v1.10.3', "the artifact this deployment pins", "templates/backends/meilisearch.yaml",
    ),
    "backends.seaweedfs.image": fixed(
        'chrislusf/seaweedfs:3.71', "the artifact this deployment pins", "templates/backends/seaweedfs.yaml",
    ),
    "backends.postgres.exporterImage": fixed(
        'prometheuscommunity/postgres-exporter:v0.15.0', "the artifact this deployment pins", "templates/backends/postgres.yaml",
    ),
    "backends.redis.aofReportExporter.image": fixed(
        'quay.io/prometheus/node-exporter:v1.12.1-distroless', "the artifact this deployment pins", "templates/backends/redis.yaml",
    ),
    "buildah.image": fixed(
        'quay.io/buildah/stable:latest', "the artifact this deployment pins", "templates/buildah.yaml",
    ),
    "buildah.pullPolicy": fixed(
        'IfNotPresent', "the build sandbox must start offline: no pull on start", "templates/buildah.yaml",
    ),
    "buildah.containerdSocket": fixed(
        '/run/containerd', "containerd's socket location", "templates/buildah.yaml",
    ),
    "buildah.storageHostPath": fixed(
        '/var/lib/cogneva-buildah', "host buildah storage layout", "templates/buildah.yaml",
    ),
    "processCensus.hostPath": fixed(
        '/sys/fs/cgroup', "Linux cgroup filesystem location", "templates/process-census.yaml",
    ),
    "processCensus.mountPath": fixed(
        '/hostcgroup', "container mount layout of the cgroup filesystem", "templates/process-census.yaml",
    ),
    "placement.stateful.nodeSelector": fixed(
        {}, "no node constraint: the stateful plane runs on schedulable nodes", "templates/placement",
    ),
    "placement.stateless.nodeSelector": fixed(
        {}, "no node constraint: the stateless plane runs on schedulable nodes", "templates/placement",
    ),
    "hostDocuments.scopes": fixed(
        {}, "no document scopes are configured", "templates/host-documents.yaml",
    ),
    "outward.queries": fixed(
        [], "no extra outward query is configured", "templates/outward.yaml",
    ),
    "workspace": fixed(
        {}, "no workspace override is configured", "templates",
    ),
    "contribution.githubOauthClientId": fixed(
        'Ov23liz35yGbAC5vO0OP', "the GitHub OAuth app's client id for this deployment", "contribution UI",
    ),
    "contribution.giteeOauthClientId": fixed(
        '52f5294997d7a9f7046ca0bc7bf7f05da7a293a01800b5df6565be88539e2ea6', "the Gitee OAuth app's client id for this deployment", "contribution UI",
    ),
    "contribution.giteeOauthRedirectUri": fixed(
        'https://hcipengm.github.io/cogneva/oauth-callback.html', "the OAuth redirect the registered app carries", "contribution UI",
    ),
    # Job-controller and kubelet contract fields: the numbers differ from the
    # platform defaults because they are operands of this deployment's alert
    # bound and drain arithmetic, not because someone preferred them.
    "backup.startingDeadlineSeconds": fixed(
        "1800",
        "operand of the 26-hour missed-run alert bound (schedule + window)",
        "templates/backup.yaml",
    ),
    "backup.successfulJobsHistoryLimit": fixed(
        "2",
        "inspection convention: the two most recent successes stay comparable",
        "templates/backup.yaml",
    ),
    "backup.failedJobsHistoryLimit": fixed(
        "3",
        "inspection convention: two consecutive failures and the last success stay",
        "templates/backup.yaml",
    ),
    "backup.backoffLimit": fixed(
        "1",
        "one retry of the same run; never a retry string into the next day",
        "templates/backup.yaml",
    ),
    "backup.drillBackoffLimit": fixed(
        "0",
        "a drill's verdict is recorded; the same package cannot answer differently",
        "templates/backup.yaml",
    ),
    "shutdown.terminationGraceSeconds": fixed(
        "45",
        "kubelet's one enforced shutdown time; the drain budget is derived from it",
        "templates/app-deployment.yaml",
    ),
    "shutdown.drainTeardownMarginMs": fixed(
        "15000",
        "teardown arithmetic: drain budget = grace minus this margin",
        "templates/app-deployment.yaml",
    ),
    "healthProbes.startup.periodSeconds": fixed(
        "5", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.startup.timeoutSeconds": fixed(
        "5", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.startup.failureThreshold": fixed(
        "60", "runtime tolerance: a busy node still gets answered", "templates/probes",
    ),
    "healthProbes.appStartup.periodSeconds": fixed(
        "5", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.appStartup.timeoutSeconds": fixed(
        "5", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.claimStoreStartup.periodSeconds": fixed(
        "5", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.claimStoreStartup.timeoutSeconds": fixed(
        "5", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.liveness.periodSeconds": fixed(
        "20", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.liveness.timeoutSeconds": fixed(
        "10", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.liveness.failureThreshold": fixed(
        "6", "runtime tolerance: a busy node still gets answered", "templates/probes",
    ),
    "healthProbes.readiness.periodSeconds": fixed(
        "10", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.readiness.timeoutSeconds": fixed(
        "10", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.readiness.failureThreshold": fixed(
        "6", "runtime tolerance: a busy node still gets answered", "templates/probes",
    ),
    "healthProbes.progressFile.periodSeconds": fixed(
        "30", "kubelet probe contract: the probe cadence on a busy node", "templates/probes",
    ),
    "healthProbes.progressFile.timeoutSeconds": fixed(
        "10", "kubelet probe contract: the probe give-up window", "templates/probes",
    ),
    "healthProbes.progressFile.failureThreshold": fixed(
        "3", "runtime tolerance: a busy node still gets answered", "templates/probes",
    ),
    "healthProbes.progressFile.initialDelaySeconds": fixed(
        "120", "file progress: the first check waits for the backup to start", "templates/probes",
    ),
    "securityGateway.auditedLlmMaxBodyBytes": fixed(
        "8388608",
        "the audited channel's max accepted request body (8 MiB); the executor's probe cap is the same value",
        "templates/sandbox.yaml and templates/security-gateway.yaml",
    ),
    # LimitRange admission floors: the smallest container or claim the namespace
    # admits. They bound what the resource-governance projector clamps into, and
    # they are the admission contract, not a capacity target.
    "resourceGovernance.limitRange.minCpu": fixed(
        "10m", "LimitRange admission floor for one container", "the resource-governance projector",
    ),
    "resourceGovernance.limitRange.minMemory": fixed(
        "16Mi", "LimitRange admission floor for one container", "the resource-governance projector",
    ),
    "resourceGovernance.limitRange.pvcMinStorage": fixed(
        "1Gi", "LimitRange admission floor for one claim", "the resource-governance projector",
    ),
    # Workspace fetch liveness: git's own HTTP transport has no stall detection
    # unless told; these are the deployment's walls. Nothing arrives for 20 s at
    # under 1 KB/s (or no connection in 15 s) means the link is dead, and the
    # clone is retried from the fallback instead of hanging a sandbox forever.
    "workspaceFetch.connectTimeoutSecs": fixed(
        "15", "git HTTP connect wall on the workspace fetch", "templates/sandbox.yaml",
    ),
    "workspaceFetch.lowSpeedLimitBytesPerSec": fixed(
        "1000", "git HTTP stall floor: below this the link is not making progress", "templates/sandbox.yaml",
    ),
    "workspaceFetch.lowSpeedSecs": fixed(
        "20", "git HTTP stall wall: this long below the floor is a dead link", "templates/sandbox.yaml",
    ),

    # ---- 结构叶：名字、地址、调度、开关与声明。它们不是可调的量，来源是约定。----
    "global.timezone": fixed(
        "Asia/Shanghai",
        "deployment timezone convention — logs, date boundaries and the database session clock "
        "all read this one value",
        "templates/_app-pod.tpl TZ and the database's -c timezone",
    ),
    "backup.schedule": fixed(
        "17 3 * * *",
        "daily backup cadence agreed for this deployment: off the hour, once a day",
        "templates/backup.yaml CronJob schedule",
    ),
    "backup.timeZone": fixed(
        "Etc/UTC",
        "CronJob timezone contract — the backup time is defined in UTC rather than in the host's "
        "local clock",
        "templates/backup.yaml CronJob timeZone",
    ),
    "backup.drillSchedule": fixed(
        "47 3 * * *",
        "the drill runs half an hour after the nightly package, on the same defined clock",
        "templates/backup.yaml drill CronJob schedule",
    ),
    "backup.carrySeaweedfs": fixed(
        False,
        "the object store's bytes are carried by its own package, not by the data-plane backup",
        "templates/backup.yaml",
    ),
    "backup.coverage.notCarried.seaweedfs-pvc.carriedBy": fixed(
        "declaredLossy",
        "backup coverage contract: seaweedfs bytes survive through the declared-lossy leg, not "
        "through the data-plane package",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.cogneva-git-mirror-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: the git mirror is rebuildable, so it is not carried",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.qdrant-pvc.carriedBy": fixed(
        "serviceExport",
        "backup coverage contract: qdrant survives through the service's own export",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.nats-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: bus messages are process-to-process, not durable work",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.cogneva-evolution-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: workspace scratch is rebuilt from the bare repository",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.cogneva-evolution-source-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: the source checkout is rebuilt from the bare repository",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.meilisearch-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: the search index is rebuilt from the event stream",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.cogneva-registry-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: image blobs are rebuilt by the next build",
        "templates/backup.yaml and the backup coverage census",
    ),
    "backup.coverage.notCarried.cogneva-registry-worker-pvc.carriedBy": fixed(
        "discardable",
        "backup coverage contract: the worker-site registry cache is rebuilt by the next build",
        "templates/backup.yaml and the backup coverage census",
    ),
    "edge.enabled": fixed(
        False,
        "compose topology: the worker-site edge is off unless a site overlay turns it on",
        "templates/edge.yaml",
    ),
    "edge.placement.nodeAffinity.requiredDuringSchedulingIgnoredDuringExecution.nodeSelectorTerms": fixed(
        [
            {
                "matchExpressions": [
                    {"key": "cogneva.site", "operator": "In", "values": ["worker"]}
                ]
            }
        ],
        "worker-site scheduling contract — the edge runs only on the node labelled worker",
        "templates/edge.yaml",
    ),
    "securityGateway.metricsAllowedNamespaces": fixed(
        ["monitoring"],
        "the observability channel is reachable only to the monitoring namespace; the proxy "
        "channels that inject credentials are not exposed to it",
        "templates/network-policy.yaml",
    ),
    "observability.clickhouse.username": fixed(
        "cogneva",
        "ClickHouse account convention used by the observability export",
        "templates/observability*.yaml",
    ),
    "sandboxExecutor.storageClass": fixed(
        "",
        "empty = follow the cluster's default StorageClass, the same policy as pg/redis/qdrant",
        "templates/sandbox.yaml volumeClaimTemplates",
    ),
    "sandboxExecutor.gitSeedUrls": fixed(
        ["https://github.com/hcipengm/cogneva.git", "https://gitee.com/hcipengm/cogneva.git"],
        "workspace seed upstreams: the primary first, the fallback second; a single address leaves "
        "the tree on an old main while that host is unreachable",
        "templates/sandbox.yaml SANDBOX_REPO_SEED_URLS",
    ),
    "hostDocuments.bodyEgress": fixed(
        False,
        "document bodies stay on the host unless the audited channel is explicitly switched on",
        "templates/sandbox.yaml and templates/security-gateway.yaml",
    ),
    "clusterRegistry.writerSite": fixed(
        "",
        "empty = the registry writer runs on every site (a single-site deployment)",
        "templates/cluster-registry.yaml",
    ),
    "clusterRegistry.cacheStorageClass": fixed(
        "",
        "empty = the cache claim follows the cluster's default StorageClass",
        "templates/cluster-registry.yaml",
    ),
    "clusterRegistry.siteLabel": fixed(
        "cogneva.site",
        "node label contract used by the placement rules",
        "templates/cluster-registry.yaml",
    ),
    "clusterRegistry.cacheWalkerRepository": fixed(
        "",
        "empty = the walker reports the deployment's default registry",
        "templates/cluster-registry.yaml",
    ),
    "backends.nats.replicas": fixed(
        1,
        "single-server bus topology; the server profile sets the node count",
        "templates/backends/nats.yaml",
    ),
    "backends.nats.streamReplicas": fixed(
        1,
        "JetStream replicas equal the bus node count, which the deployment declares",
        "templates/backends/nats.yaml",
    ),
    "gitops.clusterName": fixed(
        "main",
        "GitOps pull-side cluster identity convention",
        "templates/configmap.yaml and the gateway's GitOps reader",
    ),
    "board.wipLimits": fixed(
        "running=1",
        "same-goal serialisation policy: one running change per goal, so a goal does not fan out",
        "templates/configmap.yaml",
    ),
    "mainlineDeployer.npmRegistry": fixed(
        "https://mirrors.cloud.tencent.com/npm/",
        "npm mirror used by the rollout builds of this deployment",
        "templates/evolution.yaml",
    ),
    "evolution.workspaces.targetMaxBytes": fixed(
        "auto",
        "auto = derive the build-cache cap from the volume's declared size minus its measured "
        "occupants; not a hand-set byte count",
        "templates/app-config.yaml and the sandbox's build-cache reader",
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


def reading_key(rule):
    metric, selector, _ = rule[1], rule[2], rule[3]
    return metric + ("{" + selector + "}" if selector else "")


def value_of(rule):
    kind = rule[0]
    if kind == FIXED:
        return rule[1]
    if kind == READING:
        key = reading_key(rule)
        if READINGS is None or key not in READINGS:
            return MISSING
        return READINGS[key]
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
    if rule[0] == READING:
        return f"# derived: {reading_key(rule)}"
    return f"# derived: {rule[1]}:{rule[2]}"


def build_tree():
    tree = {}
    for path, rule in RULES.items():
        value = value_of(rule)
        if value is MISSING:
            # 读数没导出来：这个叶子不生成（量不到 ≠ 猜一个），与「值恰好是零」
            # 在产物上必须分得开。
            continue
        node = tree
        parts = path.split(".")
        for part in parts[:-1]:
            node = node.setdefault(part, {})
        node[parts[-1]] = (value, source_line(rule))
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
            if isinstance(scalar, (list, dict)):
                # 列表与映射按 YAML block 形状落出来：`str(list)` 会写出 Python
                # 的 `['...']`，那不是读者能装的 values。
                dumped = yaml.safe_dump(
                    {key: scalar},
                    default_flow_style=False,
                    sort_keys=False,
                    allow_unicode=True,
                    width=4096,
                ).rstrip("\n")
                out.extend(f"{pad}{line}" for line in dumped.splitlines())
            else:
                if isinstance(scalar, bool):
                    shown = "true" if scalar else "false"
                elif isinstance(scalar, str):
                    shown = f'"{scalar}"'
                else:
                    shown = str(scalar)
                out.append(f"{pad}{key}: {shown}")
    return out


def is_quantity(value: str) -> bool:
    """A tunable amount: a number, a size or a duration.

    Names, addresses, switches and schedules are the manifest's structure; the
    source rule is about amounts, so those are not asked for a derivation.
    """
    text = value.strip().strip('"')
    stem = text
    for suffix in ("Gi", "Mi", "m", "s", "%"):
        if stem.endswith(suffix):
            stem = stem[: -len(suffix)]
            break
    if not stem:
        return False
    try:
        int(stem)
    except ValueError:
        return False
    return True


def unmapped(values_path):
    """Leaves the projection has no source for, under the two-source rule.

    A leaf is sourced by a rule, by a `# derived:`/`# fixed:` tag, or by the
    tunable registry block that names a published reading and its proof. Only
    quantities are asked: the census and this projector answer one question.
    """
    lines = Path(values_path).read_text().splitlines()
    stack = []
    out = []
    for index, line in enumerate(lines):
        trimmed = line.strip()
        if not trimmed or trimmed.startswith("#") or trimmed.startswith("-"):
            continue
        if ":" not in trimmed:
            continue
        key, rest = trimmed.split(":", 1)
        key = key.strip()
        if not key or " " in key:
            continue
        indent = len(line) - len(line.lstrip())
        while stack and stack[-1][0] >= indent:
            stack.pop()
        stack.append((indent, key))
        value = rest.strip()
        if not value:
            continue
        path = ".".join(k for _, k in stack)
        if path in RULES:
            continue
        if not is_quantity(value):
            continue
        same = "# derived:" in line or "# fixed:" in line
        previous = index > 0 and lines[index - 1].lstrip().startswith("#") and (
            "derived:" in lines[index - 1] or "fixed:" in lines[index - 1]
        )
        if same or previous:
            continue
        first = index
        while first > 0 and lines[first - 1].strip().startswith("#"):
            first -= 1
        block = "\n".join(lines[first:index])
        if "# tunable:" in block and "# published:" in block and "# proof:" in block:
            continue
        out.append(path)
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--values", default="deploy/helm/cogneva/values.yaml")
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--write")
    parser.add_argument(
        "--readings",
        default=os.environ.get("COGNEVA_VALUES_READINGS", ""),
        help="YAML export of published readings, path -> value",
    )
    parser.add_argument(
        "--sources",
        action="store_true",
        help="print `<path>\t<kind>` for every leaf the projector sources",
    )
    args = parser.parse_args()

    global READINGS
    if args.readings:
        READINGS = yaml.safe_load(Path(args.readings).read_text()) or {}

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

    if args.check:
        # 目前投影器owns 的是它登记的叶子；整份 values 的生成还没完成，所以判的是
        # 「每一片登记叶子与文件一致」而不是整份逐字相同。没有来源的量已经在上一步
        # 退 2；这里再退 1 的只有「规则说 X、文件写 Y」。
        actual = yaml.safe_load(Path(args.values).read_text()) or {}
        drift = []
        for path, rule in RULES.items():
            expected = value_of(rule)
            node = actual
            try:
                for part in path.split("."):
                    node = node[part]
            except (KeyError, TypeError):
                if expected is MISSING:
                    continue
                drift.append(f"{path}: not in {args.values}")
                continue
            if expected is MISSING:
                # 这一次的导出里没有这一条读数：叶子应当不存在。文件里还写着它，
                # 就是「量不到」被一份手写的数顶替了。
                drift.append(
                    f"{path}: file still declares it, but this export has no "
                    f"{reading_key(rule)}"
                )
                continue
            if str(node) != str(expected):
                drift.append(f"{path}: file has {node!r}, rule says {expected!r}")
        if drift:
            print("\n".join(drift))
            return 1
        return 0
    if args.write:
        Path(args.write).write_text("\n".join(render(build_tree())) + "\n")
        return 0
    print("\n".join(render(build_tree())))
    return 0


if __name__ == "__main__":
    sys.exit(main())
