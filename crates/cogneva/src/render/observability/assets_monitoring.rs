//! Generated deployment asset group — owned by the typed renderer.
#![allow(clippy::all)]

use super::ObservabilityFile;

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: r#"monitoring/00-namespace.yaml"#,
        contents: r#"apiVersion: v1
kind: Namespace
metadata:
  name: monitoring
"#,
    },
    ObservabilityFile {
        path: r#"monitoring/kube-state-metrics.yaml"#,
        contents: r#"apiVersion: v1
kind: ServiceAccount
metadata:
  name: kube-state-metrics
  namespace: monitoring
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: kube-state-metrics
rules:
  - apiGroups: [""]
    resources: [configmaps, secrets, nodes, pods, services, resourcequotas, persistentvolumeclaims, persistentvolumes, namespaces]
    verbs: [list, watch]
  - apiGroups: [apps]
    resources: [daemonsets, deployments, replicasets, statefulsets]
    verbs: [list, watch]
  - apiGroups: [batch]
    resources: [cronjobs, jobs]
    verbs: [list, watch]
  - apiGroups: [autoscaling]
    resources: [horizontalpodautoscalers]
    verbs: [list, watch]
  - apiGroups: [policy]
    resources: [poddisruptionbudgets]
    verbs: [list, watch]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata:
  name: kube-state-metrics
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: ClusterRole
  name: kube-state-metrics
subjects:
  - kind: ServiceAccount
    name: kube-state-metrics
    namespace: monitoring
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: kube-state-metrics
  namespace: monitoring
spec:
  replicas: 1
  selector:
    matchLabels: {app: kube-state-metrics}
  template:
    metadata:
      labels: {app: kube-state-metrics}
    spec:
      serviceAccountName: kube-state-metrics
      nodeSelector:
        cogneva.site: server
      containers:
        - name: kube-state-metrics
          image: m.daocloud.io/registry.k8s.io/kube-state-metrics/kube-state-metrics:v2.13.0
          ports:
            - {name: http, containerPort: 8080}
          resources:
            requests: {cpu: 50m, memory: 128Mi}
            limits: {cpu: 500m, memory: 512Mi}
---
apiVersion: v1
kind: Service
metadata:
  name: kube-state-metrics
  namespace: monitoring
spec:
  selector: {app: kube-state-metrics}
  ports:
    - {name: http, port: 8080, targetPort: http}
"#,
    },
    ObservabilityFile {
        path: r#"monitoring/loki.yaml"#,
        contents: r#"apiVersion: v1
kind: ConfigMap
metadata:
  name: loki-config
  namespace: monitoring
data:
  loki.yaml: |
    auth_enabled: false
    server:
      http_listen_port: 3100
      grpc_listen_port: 9096
    common:
      path_prefix: /loki
      storage:
        filesystem:
          chunks_directory: /loki/chunks
          rules_directory: /loki/rules
      replication_factor: 1
      ring:
        kvstore:
          store: inmemory
    schema_config:
      configs:
        - from: 2024-01-01
          store: tsdb
          object_store: filesystem
          schema: v13
          index:
            prefix: index_
            period: 24h
    limits_config:
      allow_structured_metadata: true
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: loki
  namespace: monitoring
spec:
  replicas: 1
  strategy: {type: Recreate}
  selector:
    matchLabels: {app: loki}
  template:
    metadata:
      labels: {app: loki}
    spec:
      nodeSelector:
        cogneva.site: server
      containers:
        - name: loki
          image: grafana/loki:2.9.8
          args: ["-config.file=/etc/loki/loki.yaml"]
          ports:
            - {name: http, containerPort: 3100}
          # 探针预算显式给出：kubelet 默认 timeoutSeconds 1 秒、failureThreshold 3 次，
          # 共址构建时节点负载会把默认值判成失败。与 chart 的 healthProbes.readiness 取同一对值。
          readinessProbe:
            timeoutSeconds: 10
            failureThreshold: 6
            httpGet: {path: /ready, port: http}
            timeoutSeconds: 10
            failureThreshold: 6
          resources:
            requests: {cpu: 100m, memory: 256Mi}
            limits: {cpu: 1, memory: 1Gi}
          volumeMounts:
            - {name: config, mountPath: /etc/loki}
            - {name: data, mountPath: /loki}
      volumes:
        - name: config
          configMap: {name: loki-config}
        - name: data
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: loki
  namespace: monitoring
spec:
  selector: {app: loki}
  ports:
    - {name: http, port: 3100, targetPort: http}
"#,
    },
    ObservabilityFile {
        path: r#"monitoring/node-exporter.yaml"#,
        contents: r#"# Host disk/live-IO readings: the A6 wear rule reads
# `node_disk_io_time_seconds_total`, which no platform component produces —
# the host-ledger reads cgroup memory faces, not block devices, and the
# k8s-standard profile's Prometheus config has always expected a node-exporter
# job that the k3s profile never deployed. This is that exporter: one pod per
# node, reading /proc and /sys through read-only host mounts, serving the
# standard node_exporter surface on the node's own :9100. It carries no
# platform credentials and writes nothing.
apiVersion: apps/v1
kind: DaemonSet
metadata:
  name: node-exporter
  namespace: monitoring
  labels:
    app: node-exporter
spec:
  selector:
    matchLabels:
      app: node-exporter
  template:
    metadata:
      labels:
        app: node-exporter
    spec:
      hostNetwork: true
      tolerations:
        - operator: Exists
      containers:
        - name: node-exporter
          image: prom/node-exporter:v1.8.2
          args:
            - --path.procfs=/host/proc
            - --path.sysfs=/host/sys
            - --path.rootfs=/host/root
            - --collector.filesystem.mount-points-exclude=^/(sys|proc|dev|host|etc)($$|/)
          ports:
            - name: metrics
              containerPort: 9100
              hostPort: 9100
          resources:
            requests: {cpu: "10m", memory: "32Mi"}
            limits: {cpu: "200m", memory: "128Mi"}
          securityContext:
            readOnlyRootFilesystem: true
            runAsNonRoot: true
            runAsUser: 65534
          volumeMounts:
            - {name: proc, mountPath: /host/proc, readOnly: true}
            - {name: sys, mountPath: /host/sys, readOnly: true}
            - {name: root, mountPath: /host/root, readOnly: true, mountPropagation: HostToContainer}
      volumes:
        - {name: proc, hostPath: {path: /proc}}
        - {name: sys, hostPath: {path: /sys}}
        - {name: root, hostPath: {path: /}}
"#,
    },
    ObservabilityFile {
        path: r#"monitoring/prometheus.yaml"#,
        contents: r#"apiVersion: v1
kind: ConfigMap
metadata:
  name: prometheus-config
  namespace: monitoring
data:
  prometheus.yml: |
    global:
      scrape_interval: 30s
      evaluation_interval: 30s
    scrape_configs:
      - job_name: cogneva
        # The timeout covers the longest answer the endpoint can give: the
        # gateway's own request deadline is 30s, so a scrape that has not come
        # back by then never will — it gets a 408 from the application itself.
        # Prometheus requires the timeout to be no larger than the interval,
        # which is why the interval is 30s as well. The default 10s instead
        # cut the answer short while it was still being assembled (measured:
        # 22.4s under load before the store read was batched per kind).
        scrape_timeout: 30s
        metrics_path: /metrics
        static_configs:
          - targets: ["cogneva.cogneva.svc.cluster.local:8080"]
      - job_name: prometheus
        static_configs:
          - targets: ["localhost:9090"]
      - job_name: kube-state-metrics
        static_configs:
          - targets: ["kube-state-metrics.monitoring.svc.cluster.local:8080"]
      # 拓扑面的读数：redis 的 INFO/WAL 走 textfile exporter（9100），
      # Qdrant 自带 /metrics。两者都在 server 站，抓取与主应用同站。
      - job_name: cogneva-redis
        static_configs:
          - targets: ["redis.cogneva.svc.cluster.local:9100"]
      - job_name: cogneva-qdrant
        metrics_path: /metrics
        static_configs:
          - targets: ["qdrant.cogneva.svc.cluster.local:6333"]
      # Patroni's REST API exports its own state; the read-write service
      # follows the primary role, so this scrapes whichever instance holds it.
      - job_name: cogneva-patroni
        metrics_path: /metrics
        static_configs:
          - targets: ["cogneva-pg2.cogneva.svc.cluster.local:8008"]
      # The EasyTier key-age readings come from the admitter, a host process on
      # the server site rather than a Pod: the goal is a node target, selected by
      # the label the bootstrap puts on the machine that armed it. No machine
      # name is written here; a node that does not carry the label is not scraped,
      # so "no admitter" stays visible as no series rather than a fake zero.
      - job_name: cogneva-admitter
        metrics_path: /metrics
        kubernetes_sd_configs:
          - role: node
        relabel_configs:
          - source_labels: [__meta_kubernetes_node_label_cogneva_io_admitter]
            regex: "true"
            action: keep
          - source_labels: [__meta_kubernetes_node_address_InternalIP]
            regex: (.+)
            replacement: $1:47894
            target_label: __address__
          - source_labels: [__meta_kubernetes_node_name]
            target_label: node
      # The registry's claim reading is walked inside the pod that mounts the
      # claim: the third-party registry image cannot report its own filesystem,
      # so every writer and every per-site cache runs a `volume-walker` sidecar
      # on a port named `http`. Discovering by pod/container rather than by a
      # Service name covers the writer and caches a new site creates later
      # without a second static target per site. The series this feeds is
      # `cogneva_data_volume_used_bytes`, the numerator of
      # CognevaRegistryVolumeHigh; it is NOT the API-referenced byte count
      # (`cogneva_registry_referenced_bytes`), which the evolution process
      # publishes on the main `/metrics` endpoint and which excludes unreferenced
      # blobs still occupying the disk.
      - job_name: cogneva-registry-walker
        metrics_path: /metrics
        kubernetes_sd_configs:
          - role: pod
            namespaces:
              names: [cogneva]
        relabel_configs:
          - source_labels: [__meta_kubernetes_pod_container_name]
            regex: volume-walker
            action: keep
          - source_labels: [__meta_kubernetes_pod_container_port_name]
            regex: http
            action: keep
          - source_labels:
              [__meta_kubernetes_pod_ip, __meta_kubernetes_pod_container_port_number]
            separator: ":"
            target_label: __address__
          - source_labels: [__meta_kubernetes_namespace]
            target_label: namespace
          - source_labels: [__meta_kubernetes_pod_name]
            target_label: pod
          - source_labels: [__meta_kubernetes_pod_label_cogneva_io_registry_site]
            target_label: site
      # 每节点的节点级读数（node-exporter DaemonSet，hostNetwork :9100）：A6 的
      # 磨损规则读 `node_disk_io_time_seconds_total`，这个面此前没有任何生产者。
      # 按节点发现（role: node），地址取节点 InternalIP:9100；同站走 LAN、跨站走
      # 隧道，与 pod 读数同一套站点事实。
      - job_name: node-exporter
        kubernetes_sd_configs:
          - role: node
        relabel_configs:
          - source_labels: [__meta_kubernetes_node_address_InternalIP]
            target_label: __address__
            replacement: ${1}:9100
          - source_labels: [__meta_kubernetes_node_name]
            target_label: node
      # 每个节点的镜像库走查（claim-store，DaemonSet）：它把本节点的 containerd /
      # podman / buildah 目录量成 `cogneva_image_store_bytes{store,node,part}`，也是
      # 构建缓存（A5）的读出面。按 Pod 发现而不写静态地址：节点增减就是发现面的
      # 增减；没有该容器的节点不出序列，缺席不补 0。
      - job_name: cogneva-claim-store
        metrics_path: /metrics
        kubernetes_sd_configs:
          - role: pod
            namespaces:
              names: [cogneva]
        relabel_configs:
          - source_labels: [__meta_kubernetes_pod_label_app_kubernetes_io_component]
            regex: claim-store
            action: keep
          - source_labels: [__meta_kubernetes_pod_container_name]
            regex: claim-store
            action: keep
          - source_labels: [__meta_kubernetes_pod_container_port_name]
            regex: http
            action: keep
          - source_labels:
              [__meta_kubernetes_pod_ip, __meta_kubernetes_pod_container_port_number]
            separator: ":"
            target_label: __address__
          - source_labels: [__meta_kubernetes_pod_name]
            target_label: pod
    rule_files:
      - /etc/prometheus/rules.yaml
  rules.yaml: |
    groups:
      - name: cogneva-topology
        rules:
          # reading: up{job="cogneva"} (scrape success). bound: 0 is the target
          # contract itself — a scrape that cannot complete is down, not idle.
          - alert: CognevaTargetDown
            expr: up{job="cogneva"} == 0
            for: 5m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva /metrics target down"
              description: "Prometheus未能在5m内抓取{{ $labels.instance}}；读数 up=0，界 fixed=1（可抓取即 up=1）"
          # reading: kube_pod_status_ready{condition="true"}. bound: 0 ready for
          # 10m — the deployment controller's minimum availability contract; a
          # replacement pod is not ready for a few minutes by design.
          - alert: CognevaPodNotReady
            expr: |
              kube_pod_status_ready{namespace="cogneva",condition="true"} == 0
              and on(pod, namespace) kube_pod_status_phase{namespace="cogneva",phase="Running"} == 1
            for: 10m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva pod not ready for 10m"
              description: "{{ $labels.pod }} 在 cogneva 已10m未 Ready；读数 kube_pod_status_ready=0，界 fixed=0（Ready 的定义）"
          # reading: kube_resourcequota used/hard. bound: 0.9 is
          # kube-prometheus's KubeQuotaAlmostFull threshold (named source), the
          # same ratio the quota projection keeps storage headroom above.
          # reading: kube_pod_container_status_restarts_total. bound: more than
          # one restart in 15m is a crash loop, not a rollout (a rollout makes
          # new pods, whose counter starts at zero); the kubelet's own backoff
          # starts after one crash, so one is already a fault.
          - alert: CognevaContainerRestarting
            expr: increase(kube_pod_container_status_restarts_total{namespace="cogneva"}[15m]) > 1
            for: 5m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva container {{ $labels.container }} restarting"
              description: "15m 内重启 {{ $value }} 次；读数 kube_pod_container_status_restarts_total，界 fixed=1（kubelet 退避从此起算）"
          # reading: available vs declared replicas. bound: they must be equal;
          # a deployment below its declared count for 10m is not a rollout.
          - alert: CognevaDeploymentUnavailable
            expr: |
              kube_deployment_status_replicas_available{namespace="cogneva"}
              < kube_deployment_spec_replicas{namespace="cogneva"}
            for: 10m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva deployment {{ $labels.deployment }} short of replicas"
              description: "可用副本 {{ $value }} 低于声明；读数 kube_deployment_status_replicas_available，界 fixed=spec.replicas"
          # reading: claim phase. bound: a claim pending for 10m is a binding
          # fault (WaitForFirstConsumer settles in seconds once a pod schedules).
          # reading: up{job=~"cogneva-(redis|qdrant)"}. bound: 0 — a backend
          # whose exporter cannot be scraped has no readings for its own rules.
          - alert: CognevaBackendTargetDown
            expr: up{job=~"cogneva-(redis|qdrant)"} == 0
            for: 5m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "{{ $labels.job }} scrape target down"
              description: "读数 up=0 持续 5m；界 fixed=1（可抓取即 up=1）"
          # reading: connected clients vs maxclients. bound: equality — redis
          # refuses new connections once maxclients is reached, so approaching
          # it is the fault, not a threshold someone picked.
          - alert: CognevaRedisClientsExhausted
            expr: cogneva_redis_connected_clients >= on() group_left() cogneva_redis_maxclients
            for: 5m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "redis connection slots exhausted"
              description: "读数 connected_clients={{ $value }}，界 fixed=maxclients（redis 拒绝新连接的定义）"
          # reading: age of the exporter's INFO file. bound: four report
          # intervals — the interval is published by the same exporter, so a
          # slowed clock moves both sides rather than pinning a constant.
          - alert: CognevaRedisInfoStale
            expr: time() - cogneva_redis_info_updated_timestamp_seconds > 4 * cogneva_redis_info_interval_seconds
            for: 2m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "redis INFO report is stale"
              description: "读数距今超过 4×报告间隔；界 derived=4×cogneva_redis_info_interval_seconds"
          # reading: patroni_postgres_running. bound: 0 — postgres not running
          # under Patroni is the definition of the instance being down.
          - alert: CognevaPostgresNotRunning
            expr: patroni_postgres_running == 0
            for: 5m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "postgres is not running under Patroni"
              description: "读数 patroni_postgres_running=0 持续 5m；界 fixed=0"
          # reading: patroni_primary on the read-write endpoint. bound: 0 —
          # the endpoint is selected by role=primary, so a non-primary here
          # means the role label and the service disagree.
          - alert: CognevaRwEndpointNotPrimary
            expr: patroni_primary == 0
            for: 5m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "the read-write database endpoint is not a primary"
              description: "读数 patroni_primary=0 持续 5m；界 fixed=1（RW 服务只选 role=primary）"
          - alert: CognevaPVCNotBound
            expr: kube_persistentvolumeclaim_status_phase{namespace="cogneva",phase="Pending"} == 1
            for: 10m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva PVC {{ $labels.persistentvolumeclaim }} pending"
              description: "读数 kube_persistentvolumeclaim_status_phase=Pending 持续 10m，界 fixed=Bound"
          - alert: CognevaQuotaAlmostFull
            expr: |
              kube_resourcequota{namespace="cogneva",type="used"}
              / on(resource, namespace) kube_resourcequota{namespace="cogneva",type="hard"}
              > 0.9
            for: 10m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "cogneva quota {{ $labels.resource }} above 90%"
              description: "读数 used/hard={{ $value }}，界 fixed=0.9（kube-prometheus KubeQuotaAlmostFull 的阈值）"
          # reading: cogneva_backup_run_readings{readout="latest_finish_age_seconds"}.
          # bound: 26h = the daily schedule (24h) + the controller's missed-schedule
          # window (30m) + a run's own deadline (1h) + half an hour for the package to
          # land. The three operands are chart values, so the bound is the deployment's
          # own arithmetic rather than a second opinion about backups.
          - alert: CognevaBackupStale
            expr: max(cogneva_backup_run_readings{readout="latest_finish_age_seconds"}) > 26 * 3600
            for: 30m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "no backup run has concluded in 26h"
              description: "读数 latest_finish_age_seconds={{ $value }}s，界 derived=26h（每日排期+错过窗+运行上界）"
          # reading: the absence of cogneva_backup_run_readings{readout="latest_success_age_seconds"}.
          # An absent readout is an absent fact, not a zero: this fires only when the
          # series has never existed, so "measured zero" and "never measured" stay apart.
          - alert: CognevaBackupNeverSucceeded
            expr: absent(cogneva_backup_run_readings{readout="latest_success_age_seconds"})
            for: 2h
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "no backup has ever succeeded"
              description: "读数 latest_success_age_seconds 不存在（不是 0）：账号里没有任何一次成功"
          # reading: cogneva_volume_capacity_bytes{state="peak"} vs {state="declared"}.
          # bound: the declaration itself. The capacity loop raises the declaration from
          # the measured peak each round; peak above it for two hours means the raise
          # could not be carried (clamped or refused), not that the volume is busy.
          - alert: CognevaVolumeDeclarationLagging
            expr: |
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="peak"})
              > on(persistentvolumeclaim)
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="declared"})
            for: 2h
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "claim {{ $labels.persistentvolumeclaim }} outgrew its declaration"
              description: "读数 peak={{ $value }} 超过 declared；界 derived=declared（容量回路每拍应当抬到峰值之上）"
          # reading: cogneva_easytier_key_overdue, the admitter's own verdict
          # that the key age crossed the declared policy ceiling. bound: 1 is
          # that verdict; the ceiling itself travels with the reading (record's
          # policy_max_seconds, else COGNEVA_ADMITTER_KEY_MAX_AGE_SECS, else
          # the 90-day default), so the rule never pins a second copy of it.
          # 5m outlasts several 30s scrape intervals: one missed scrape must not
          # page as a rotation.
          - alert: CognevaEasytierKeyOverdue
            expr: cogneva_easytier_key_overdue == 1
            for: 5m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "EasyTier network key is over the declared age ceiling"
              description: "读数 cogneva_easytier_key_overdue=1 持续 5m：密钥年龄超过声明上限，按两阶段轮换 runbook 轮换；界 derived=admitter 记录里的 policy_max_seconds（缺省 90 天）"
          # reading: cogneva_easytier_key_present, whether the admitter could
          # read the rotation record at scrape time. bound: 0 means
          # unmeasurable (record missing/broken, or its timestamp in the
          # future) — absence of signal is not age 0, and a lost record must
          # page instead of reading as a freshly rotated key.
          - alert: CognevaEasytierKeyRotationUnreadable
            expr: cogneva_easytier_key_present == 0
            for: 15m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "EasyTier key rotation record unreadable for 15m"
              description: "读数 cogneva_easytier_key_present=0 持续 15m：轮换记录缺失/损坏/时刻在未来；「量不到」不是年龄 0，先恢复 /var/lib/cogneva/admitter/key-rotation.json"
          # reading: cogneva_workload_lane_waiting / cogneva_workload_lane_holding /
          # cogneva_workload_lane_capacity / cogneva_workload_replicas{source}
          # (workload_resources loop). bound: derived — the queue law sets
          # target = ceil((holding + waiting) / lanes_per_replica), so whenever a
          # replica reports lanes > 0 (source="derived"), capacity =
          # lanes_per_replica * target >= holding + waiting. Firing means jobs
          # are waiting while answered lane capacity cannot even hold the
          # running jobs (capacity <= holding), or no answer carried a usable
          # lane count so replicas sit at the seed (source="seed"). 15m is
          # three 300s loop ticks; queue growth is immediate in one tick.
          - alert: CognevaWorkloadQueueStarved
            expr: |
              (max by (workload) (cogneva_workload_lane_waiting) > 0)
              and on (workload)
              (
                (
                  max by (workload) (cogneva_workload_lane_capacity)
                  <= on (workload) max by (workload) (cogneva_workload_lane_holding)
                )
                or on (workload)
                (max by (workload) (cogneva_workload_replicas{source="seed"}) > 0)
              )
            for: 15m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "{{ $labels.workload }} has waiting lane jobs but no lane capacity growth"
              description: "{{ $labels.workload }} 有 {{ $value }} 份任务在等位子，但容量盖不住在跑任务或副本停在 seed；读数 cogneva_workload_lane_waiting / cogneva_workload_lane_holding / cogneva_workload_lane_capacity / cogneva_workload_replicas{source}，界 derived=lanes_per_replica×target ≥ holding+waiting（source=seed 表示无可用位子数，副本停在种子）"
          # reading: cogneva_workload_replica_lane_readings (workload_resources
          # loop). bound: fixed=0 — zero replicas answering GET /lane means the
          # queue is unmeasured, not empty: the loop holds replicas at seed and
          # publishes no lane_capacity. 15m outlasts three 300s ticks so one
          # missed scrape or pod roll does not page.
          - alert: CognevaWorkloadQueueUnanswered
            expr: max by (workload) (cogneva_workload_replica_lane_readings) == 0
            for: 15m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "no {{ $labels.workload }} replica answered its lane queue for 15m"
              description: "{{ $labels.workload }} 连续 15m 没有一副副本答上 GET /lane；读数 cogneva_workload_replica_lane_readings=0，界 fixed=0（0=量不到而非队空，副本停在 seed 且不发 lane_capacity）"
          # A5：把每节点 buildah 走查（job `cogneva-claim-store`, store="buildah"）
          # 折成 build-target 的标签形状。值就是 claim-store 量到的字节；没有
          # buildah 库的节点不出序列（缺席不补 0）。这条规则是下面
          # CognevaBuildCacheOverCap 的输入——没有它，那条告警的表达式一直是空的。
          - record: cogneva_build_target_bytes
            expr: |
              max by (node, dir, layer) (
                label_replace(
                  label_replace(
                    sum by (node) (cogneva_image_store_bytes{store="buildah"}),
                    "dir", "buildah:$1", "node", "(.*)"
                  ),
                  "layer", "buildah", "node", "(.*)"
                )
              )
          # reading: sum by (dir) (cogneva_build_target_bytes{dir,layer}) against
          # cogneva_build_target_bytes_cap{dir,source} — the same walk total the
          # reclaim pass checks (the task brief spelled the cap
          # cogneva_build_target_cap_bytes; the emitter's name is
          # cogneva_build_target_bytes_cap). bound: the cap series itself —
          # derived when source="derived" (peak x 120% clamped by volume free
          # space), fixed when source="override". 15m lets the next scan pass
          # reclaim a build's transient overshoot before paging.
          - alert: CognevaBuildCacheOverCap
            expr: |
              sum by (dir) (cogneva_build_target_bytes)
              > on (dir) group_left (source)
              max by (dir, source) (cogneva_build_target_bytes_cap)
            for: 15m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "build cache {{ $labels.dir }} is above its cap"
              description: "构建缓存 {{ $labels.dir }} 各层合计超过上限（cap 来源 {{ $labels.source }}）；读数 sum by (dir) (cogneva_build_target_bytes) > cogneva_build_target_bytes_cap，界随 cap 读数走：derived=峰值×120%（受卷空闲钳制，source=derived）或 fixed=部署 override（source=override）"
          # reading: cogneva_data_volume_used_bytes{persistentvolumeclaim=~
          # "cogneva-registry(-[a-z0-9-]+)?-pvc"} /
          # kube_persistentvolumeclaim_resource_requests_storage_bytes.
          # Covers the writer claim and every per-site cache claim (writer
          # `cogneva-registry-pvc`, cache `cogneva-registry-<site>-pvc`).
          # The numerator is the registry sidecar's filesystem walk, NOT
          # cogneva_registry_referenced_bytes: blobs no tag references still
          # occupy the disk (2026-09-27: 3.74 GiB referenced vs 7.4 GiB used).
          # It is scraped by job `cogneva-registry-walker`, whose pod discovery
          # selects the `volume-walker` container/port; the writer and every
          # per-site cache sidecar answer it. The API-referenced series is a
          # different quantity published by the evolution process on the main
          # endpoint and is not an input here.
          # bound: fixed=0.9 — the same 90% headroom line as CognevaQuotaAlmostFull
          # (kube-prometheus KubeQuotaAlmostFull), below the 1.0 over-declared
          # line so buildah push has room before the claim fills.
          - alert: CognevaRegistryVolumeHigh
            expr: |
              max by (namespace, persistentvolumeclaim) (
                cogneva_data_volume_used_bytes{persistentvolumeclaim=~"cogneva-registry(-[a-z0-9-]+)?-pvc"}
              )
              / on (namespace, persistentvolumeclaim)
              kube_persistentvolumeclaim_resource_requests_storage_bytes{namespace="cogneva", persistentvolumeclaim=~"cogneva-registry(-[a-z0-9-]+)?-pvc"}
              > 0.9
            for: 15m
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "registry volume {{ $labels.persistentvolumeclaim }} is above 90% full"
              description: "registry 卷 {{ $labels.persistentvolumeclaim }} 已用/声明={{ $value }}（>90%）；读数 cogneva_data_volume_used_bytes{persistentvolumeclaim=~\"cogneva-registry(-[a-z0-9-]+)?-pvc\"} / kube_persistentvolumeclaim_resource_requests_storage_bytes（不用 cogneva_registry_referenced_bytes：无 tag 引用的孤儿层仍占盘），界 fixed=0.9（同 KubeQuotaAlmostFull 水位线，低于 1.0 超声明线）"
          # reading: cogneva_registry_unreferenced_manifest_oldest_age_seconds,
          # published by the registry volume-walker from the revision links no
          # tag points at. The volume gauge and the referenced-bytes API cannot
          # separate a fresh orphan from one a retention window should already
          # have removed; this is the age of the oldest one.
          # bound: fixed=604800 (7d) -- the deployer's tag retention window is
          # the policy that decides what may stay, and an unreferenced manifest
          # older than a week is debt a restart has not reclaimed.
          - alert: CognevaRegistryUnreferencedManifestsOld
            expr: |
              max by (namespace, persistentvolumeclaim) (
                cogneva_registry_unreferenced_manifest_oldest_age_seconds
              ) > 604800
            for: 1h
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "registry {{ $labels.persistentvolumeclaim }} has an unreferenced manifest older than 7d"
              description: "registry 卷 {{ $labels.persistentvolumeclaim }} 最老的无 tag manifest 已 {{ $value }}s；读数 cogneva_registry_unreferenced_manifest_oldest_age_seconds，界 fixed=604800（7d，部署器 tag 保留窗）；配套的 cogneva_registry_unreferenced_manifest_{count,bytes} 说明债务大小，重启 registry 的 initContainer 会跑 garbage-collect -m"
          # reading: cogneva_backup_run_readings{readout="offsite_remote_newest_age_seconds"}
          # — newest snapshot age reported by the restic offsite repository
          # itself, not the local backup package age (CognevaBackupStale).
          # Companion freshness on cogneva_backup_run_readings_observed_timestamp_seconds
          # drops a stopped publisher rather than reading its last age forever.
          # bound: fixed=93600 (26h: daily schedule + startingDeadlineSeconds +
          # runDeadlineSeconds + headroom, the backup family's shared bound);
          # freshness bound derived=6 x 300s reading-loop pass (1800s).
          - alert: CognevaBackupOffsiteStale
            expr: |
              max(
                cogneva_backup_run_readings{readout="offsite_remote_newest_age_seconds"}
                and (
                  (time() - cogneva_backup_run_readings_observed_timestamp_seconds{readout="offsite_remote_newest_age_seconds"}) < 1800
                )
              ) > 93600
            for: 15m
            labels: {severity: critical, cogneva_io_managed: "true"}
            annotations:
              summary: "newest offsite repository snapshot is older than 26h"
              description: "异地 restic 仓最新快照已 {{ $value }} 秒未更新（>26h）；读数 cogneva_backup_run_readings{readout=\"offsite_remote_newest_age_seconds\"}（仓自报快照年龄，区别于本地 CognevaBackupStale），界 fixed=93600（日排班+启动宽限+运行上限+余量），新鲜度合取 <1800s 为 derived=6×300s 读数拍距"
          # reading: cogneva_volume_capacity_bytes{persistentvolumeclaim,state}
          # with state="declared" vs state="granted". Opposite direction from
          # CognevaVolumeDeclarationLagging (peak > declared): here the request
          # was raised past what storage handed back, so used/declared reads
          # diluted by capacity the volume does not have (local-path declares
          # allowVolumeExpansion with no resizer). The second branch is the
          # unmeasured case: a declared size with no granted series means the
          # loop never read the claim's capacity, not that the gap is zero.
          # bound: fixed=granted (0 gap); 1h excludes a normal CSI expansion.
          - alert: CognevaVolumeDeclaredAheadOfGranted
            expr: |
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="declared"})
              > on (persistentvolumeclaim)
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="granted"})
              or
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="declared"})
              unless on (persistentvolumeclaim)
              max by (persistentvolumeclaim) (cogneva_volume_capacity_bytes{state="granted"})
            for: 1h
            labels: {severity: warning, cogneva_io_managed: "true"}
            annotations:
              summary: "PVC {{ $labels.persistentvolumeclaim }} has declared size ahead of or without a granted reading"
              description: "PVC {{ $labels.persistentvolumeclaim }} 声明已抬但存储 1h 未授予，或 granted 读数缺失（声明={{ $value }} 字节）；读数 cogneva_volume_capacity_bytes{state=\"declared\"} vs {state=\"granted\"}，界 fixed=granted（差=0）；granted 缺失表示容量未被读到，不是差为零"

          # A6：本机 NVMe 在 5 分钟窗口里 util 超过 50% 的占比（与 operator 清单
          # 15-prometheusrule-host-readings 同一条规则；静态 Prometheus 只读这一份）。
          # 只读 `node_disk_io_time_seconds_total`：`*_time_seconds_total` 在多队列下
          # 累加的是请求在飞时间；`io_time` 是唯一被时钟界住的写法。`> bool 0.5`
          # 不能省：过滤比较会把 0 的采样丢光，avg_over_time 就只平均剩下的 1。
          - record: cogneva_host_nvme_util_over_50_fraction_5m
            expr: |
              avg by (node, device) (
                avg_over_time(
                  (rate(node_disk_io_time_seconds_total{device=~"nvme.+"}[1m]) > bool 0.5)[5m:1m]
                )
              )
              and on (node, device)
              (
                count_over_time(node_disk_io_time_seconds_total{device=~"nvme.+"}[10m])
                > count_over_time(node_disk_io_time_seconds_total{device=~"nvme.+"}[5m])
              )
          # A6 的界是规格里的固定比例：任一 5 分钟窗口里超过 50% 的占比不得超过 20%。
          # `for: 5m` 要求连续两个窗口都越界；占比高说明写载荷还在本机（构建缓存、
          # 镜像层、备份），先挪走写载荷，不要用这条判换盘。
          - alert: CognevaHostNvmeUtilOverBudget
            expr: max by (node, device) (cogneva_host_nvme_util_over_50_fraction_5m) > 0.2
            for: 5m
            labels:
              cogneva_io_managed: "true"
              cogneva_io_face: "资源管理"
              severity: warning
            annotations:
              summary: "NVMe {{ $labels.device }} 的 5 分钟 util>50% 占比是 {{ $value | humanizePercentage }}，超过 20%"
              description: "读数 cogneva_host_nvme_util_over_50_fraction_5m 是 node_disk_io_time_seconds_total 的 1 分钟 rate 在 5 分钟窗口内超过 0.5 的采样占比；界 20% 来自 specs/multi-site-deployment.md A6。占比高说明写载荷还在本机（构建缓存/镜像层/备份），先挪走写载荷；盘寿命看 cogneva_host_nvme_wear_headroom_pct 那一族。"

---
apiVersion: v1
kind: ServiceAccount
metadata:
  name: prometheus
  namespace: monitoring
---
# Node discovery is how the host-side readings get scraped without a machine
# list. The role grants exactly the one object that discovery reads.
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: cogneva-prometheus-node-discovery
rules:
  - apiGroups: [""]
    resources: ["nodes", "pods"]
    verbs: ["get", "list", "watch"]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata:
  name: cogneva-prometheus-node-discovery
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: ClusterRole
  name: cogneva-prometheus-node-discovery
subjects:
  - kind: ServiceAccount
    name: prometheus
    namespace: monitoring
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cog-observability-prometheus
  namespace: monitoring
spec:
  replicas: 1
  strategy: {type: Recreate}
  selector:
    matchLabels: {app: prometheus}
  template:
    metadata:
      labels: {app: prometheus}
    spec:
      serviceAccountName: prometheus
      nodeSelector:
        cogneva.site: server
      containers:
        - name: prometheus
          image: prom/prometheus:v2.55.0
          args:
            - --config.file=/etc/prometheus/prometheus.yml
            - --storage.tsdb.path=/prometheus
            - --web.enable-lifecycle
          ports:
            - {name: http, containerPort: 9090}
          # 探针预算显式给出：kubelet 默认 timeoutSeconds 1 秒、failureThreshold 3 次，
          # 共址构建时节点负载会把默认值判成失败。与 chart 的 healthProbes.readiness 取同一对值。
          readinessProbe:
            timeoutSeconds: 10
            failureThreshold: 6
            httpGet: {path: /-/ready, port: http}
          resources:
            requests: {cpu: 200m, memory: 512Mi}
            limits: {cpu: 2, memory: 4Gi}
          volumeMounts:
            - {name: config, mountPath: /etc/prometheus}
            - {name: data, mountPath: /prometheus}
      volumes:
        - name: config
          configMap: {name: prometheus-config}
        - name: data
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: cog-observability-prometheus
  namespace: monitoring
spec:
  selector: {app: prometheus}
  ports:
    - {name: http, port: 9090, targetPort: http}
"#,
    },
];
