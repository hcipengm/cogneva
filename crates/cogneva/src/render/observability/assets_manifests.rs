//! Generated observability stack assets — owned by the typed renderer.
//! Do not hand-edit rendered manifests; change the declarative definitions and re-render.

use super::ObservabilityFile;

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: r#"manifests/01-namespace.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
apiVersion: v1
kind: Namespace
metadata:
  name: monitoring
  labels:
    name: monitoring
    app.kubernetes.io/part-of: cog-observability
---
# ResourceQuota — 防止可观测性组件耗尽集群资源
apiVersion: v1
kind: ResourceQuota
metadata:
  name: monitoring-quota
  namespace: monitoring
spec:
  hard:
    requests.cpu: "10"
    requests.memory: 20Gi
    limits.cpu: "20"
    limits.memory: 40Gi
    persistentvolumeclaims: "20"
    services: "20"
---
# LimitRange — 默认资源限制，防止 Pod 无限制申请资源
apiVersion: v1
kind: LimitRange
metadata:
  name: monitoring-limits
  namespace: monitoring
spec:
  limits:
    - default:
        cpu: 500m
        memory: 512Mi
      defaultRequest:
        cpu: 100m
        memory: 128Mi
      type: Container
"#,
    },
    ObservabilityFile {
        path: r#"manifests/02-networkpolicy.yaml"#,
        contents: r#"# NetworkPolicy — 商用网络隔离
# 限制 monitoring namespace 内外的网络访问
#
# 注意：首条策略对 monitoring 全体 Pod 做 ingress 默认拒绝，放行来源按标签匹配
# ingress controller。若 ingress controller 以 hostNetwork 模式运行（如本机
# ingress-nginx 的部署方式），其流量源地址是节点 IP，无法被
# namespaceSelector+podSelector 匹配，会把反代流量全部拦下。
# 因此：hostNetwork 形态暂不应用本文件（见 scripts/install.sh），
# 生产形态（controller 以 Pod 网络运行）再启用。

apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: allow-monitoring-ingress
  namespace: monitoring
spec:
  podSelector: {}
  policyTypes:
    - Ingress
    - Egress
  ingress:
    # 允许 Ingress Controller 访问 Grafana/Prometheus/Jaeger/Alertmanager
    - from:
        - namespaceSelector:
            matchLabels:
              name: kube-system
          podSelector:
            matchLabels:
              app.kubernetes.io/name: traefik
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: ingress-nginx
          podSelector:
            matchLabels:
              app.kubernetes.io/name: ingress-nginx
      ports:
        - protocol: TCP
          port: 3000    # Grafana
        - protocol: TCP
          port: 9090    # Prometheus
        - protocol: TCP
          port: 9093    # Alertmanager
        - protocol: TCP
          port: 16686   # Jaeger Query
    # 允许同一 namespace 内通信
    - from:
        - podSelector: {}
  egress:
    # 允许所有出站（Prometheus 需要抓取各 namespace 指标）
    - {}
---
# 允许 cogneva 所在 namespace 的 Pod 访问 monitoring
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: allow-cogneva-to-monitoring
  namespace: monitoring
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/name: prometheus
  policyTypes:
    - Ingress
  ingress:
    - from:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: cogneva
      ports:
        - protocol: TCP
          port: 9090
"#,
    },
    ObservabilityFile {
        path: r#"manifests/03-grafana-secrets.yaml"#,
        contents: r#"# Grafana 管理员密码 Secret 不在这里声明。
#
# 它必须是安装时随机生成、且重装/升级不覆盖的：写成清单里的字面量会把密码
# 提交进仓库（历史清不掉，等于长期公开），写成空值则每次 apply 都会把已生效
# 的密码清掉。两条路都不行，所以这个 Secret 由 install.sh 的
# ensure_grafana_admin_credentials 创建（已存在则保留），密码落一份 600 权限
# 的本地文件而不是日志；轮换用 scripts/rotate-grafana-password.sh。
---
# Alertmanager Slack Webhook Secret
# 部署前替换 ${SLACK_WEBHOOK_URL} 为实际值
apiVersion: v1
kind: Secret
metadata:
  name: alertmanager-slack-webhook
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
type: Opaque
stringData:
  url: "https://hooks.slack.com/services/YOUR/WEBHOOK/URL"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/04-servicemonitor-cogneva.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# ServiceMonitor — 让 Prometheus 自动发现 cogneva 指标端点
# 匹配 cogneva 命名空间内标签为 app.kubernetes.io/name=cogneva 的 Service
# （主应用 Service 的 8080 端口名为 http，/metrics 已验证可用）。

apiVersion: monitoring.coreos.com/v1
kind: ServiceMonitor
metadata:
  name: cogneva-metrics
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: cogneva
  endpoints:
    - port: http
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/05-podmonitor-cogneva.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# PodMonitor — 作为 ServiceMonitor 的替代方案（二选一，勿与 04 同时应用，
# 否则同一批指标被抓两份）
# 直接按 Pod 标签监控，无需经过 Service

apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: cogneva-pods
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: cogneva
  podMetricsEndpoints:
    - port: http
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/07-ingress-monitoring.yaml"#,
        contents: r#"# Ingress — 监控组件入口（grafana / prometheus），按域名路由
#
# 访问方式：在客户端 /etc/hosts 或内网 DNS 把两个域名指到承载
# traefik 的节点（或隧道出口），例如：
#   <节点IP>  grafana.cogneva.local prometheus.cogneva.local
# 家用主机无公网 IP 场景下，节点地址即隧道本机出口。
#
# 安全提示：prometheus 未做鉴权，此入口只应暴露给内网/隧道，勿对公网开放。

apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: grafana
  namespace: monitoring
spec:
  ingressClassName: traefik
  rules:
    - host: grafana.cogneva.local
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: kube-prometheus-stack-grafana   # grafana 子 chart 不吃 fullnameOverride，名随 release
                port:
                  number: 80
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: prometheus
  namespace: monitoring
spec:
  ingressClassName: traefik
  rules:
    - host: prometheus.cogneva.local
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: cog-observability-prometheus
                port:
                  number: 9090
"#,
    },
    ObservabilityFile {
        path: r#"manifests/08-servicemonitor-gateway.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# ServiceMonitor — 让 Prometheus 抓安全网关的上游池指标。
# 网关是上游池健康的唯一掌握者：llm_upstream_healthy / llm_pool_available /
# llm_pool_evidenced_recovery_unix / llm_pool_next_attempt_unix 只在这里产生，
# 主应用 Service 抓不到。后两条分开：前者是上游报告的配额恢复时刻（证据），
# 后者是我们自己的退避重试节拍，合起来看会分不出被画出来的是哪种。
# 抓的是专用观测通道（9090）：该通道只挂 /health/* 与 /metrics，不含代理路由，
# NetworkPolicy 只为它放行 monitoring 命名空间；8080/8081 会注入真上游凭证，
# 不能对监控侧开放。与主应用共用的 04-servicemonitor 分开一份，避免给不含
# 该端口的 Service 挂错端点。
apiVersion: monitoring.coreos.com/v1
kind: ServiceMonitor
metadata:
  name: cogneva-gateway-metrics
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: cogneva
      app.kubernetes.io/component: security-gateway
  endpoints:
    - port: metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/09-clickhouse.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# ClickHouse — 时序明细后端（上游状态变化 / LLM 调用结果 / 可用率曲线）。
# 网关把每次上游状态变化与调用结果批量写这里，列存 + MergeTree 支持高吞吐写入
# 与时间桶聚合；告警状态机（需行级 UPDATE）走 PostgreSQL，日志走 Loki，
# 指标走 Prometheus——四类体裁各落各的后端，不是互为备选。
#
# 凭证：clickhouse-credentials 由 install.sh 首次生成强随机密码（仓库零可用密钥），
# 并镜像写入 cogneva 命名空间的 cogneva-secrets-oob/clickhouse-password，供安全网关
# 连接（跨命名空间不能在 env 里直接引用 Secret，故安装时同步一份；写带外那一份是
# 因为只有网关读它——写进内部份等于铺给每个持内部份的业务 Pod）。
apiVersion: v1
kind: Service
metadata:
  name: clickhouse
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: clickhouse
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: clickhouse
  ports:
    - name: http
      port: 8123
      targetPort: http
      protocol: TCP
    - name: native
      port: 9000
      targetPort: native
      protocol: TCP
---
apiVersion: apps/v1
kind: StatefulSet
metadata:
  name: clickhouse
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: clickhouse
spec:
  serviceName: clickhouse
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: clickhouse
  template:
    metadata:
      labels:
        app.kubernetes.io/name: clickhouse
        app.kubernetes.io/part-of: cog-observability
    spec:
      securityContext:
        fsGroup: 101
      containers:
        - name: clickhouse
          image: clickhouse/clickhouse-server:24.8
          imagePullPolicy: IfNotPresent
          ports:
            - name: http
              containerPort: 8123
              protocol: TCP
            - name: native
              containerPort: 9000
              protocol: TCP
          env:
            - name: CLICKHOUSE_DB
              value: "cogneva"
            - name: CLICKHOUSE_USER
              value: "cogneva"
            - name: CLICKHOUSE_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: clickhouse-credentials
                  key: password
            # 允许 CLICKHOUSE_USER 自己建表（网关启动时 init_table 建 llm_events）。
            - name: CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT
              value: "1"
          volumeMounts:
            - name: data
              mountPath: /var/lib/clickhouse
          # 探针预算显式给出：kubelet 对 timeoutSeconds 默认 1 秒、failureThreshold 默认 3 次，
          # 省略就等于按空闲节点取值。共址构建把节点 load 拉到 20+ 时，连 3 秒的上限都被击穿过
          # （redis 探针曾因此被判死重启），默认的 1 秒会把好好的 Pod 判死。
          readinessProbe:
            httpGet:
              path: /ping
              port: http
            initialDelaySeconds: 10
            periodSeconds: 10
            timeoutSeconds: 10
            failureThreshold: 6
          livenessProbe:
            httpGet:
              path: /ping
              port: http
            initialDelaySeconds: 30
            periodSeconds: 20
            timeoutSeconds: 10
            failureThreshold: 5
          # 请求按实测给：稳态工作集 780–890MiB，128Mi 的请求是对调度器说的假话，节点内存
          # 压力下的驱逐排序也会把它排在最前——最该留住的旁路反而先被赶走。
          # 上限 2Gi 的依据是同一批读数：1Gi 上限下它在一个小时窗口里被 OOMKilled 五次
          # （重启计数器 03:30 起从 0 走到 5），而死前最后一个采样点就在 948MiB——不是突发
          # 超了上限，是稳态离上限只剩一成余量。装到节点更小的机器上按 allocatable 重算。
          # 抬到 3Gi 是同一个形状又长回来了：工作集对上限的比值 24 小时 p50 0.61 / p90 0.76、
          # 七天峰值 0.93，也就是稳态又贴回上限的一成以内。上限仍按本卷自己的读数定，
          # 不按节点余量定——节点现在空闲不代表摄入高峰时不抢，这条旁路被 OOMKilled 一次
          # 就没人在看日志了。
          resources:
            requests:
              cpu: 100m
              memory: 1536Mi
            limits:
              cpu: 1000m
              memory: 3Gi
  volumeClaimTemplates:
    - metadata:
        name: data
      spec:
        # 不绑定厂商 StorageClass：跟随集群默认 SC（local-path / longhorn 均可）。
        accessModes:
          - ReadWriteOnce
        resources:
          requests:
            storage: 20Gi
"#,
    },
    ObservabilityFile {
        path: r#"manifests/10-loki.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# Loki — 日志后端。安全网关的 tracing 订阅者把同一批事件镜像到这里
# （`COGNEVA_LOKI_ENABLED=true`），于是 `kubectl logs` 与 Loki 查到的是同一份内容。
# 日志→Loki、时序明细→ClickHouse、告警状态机→PostgreSQL、指标→Prometheus，
# 四类体裁各落各的后端，不是互为备选。
#
# 单二进制 + filesystem + tsdb（单节点形态，kvstore 用 inmemory，不起 memberlist）。
# 存储走 volumeClaimTemplates，跟随集群默认 SC，不绑厂商。
#
# 采集器在同目录的 `27-log-collector.yaml`：网关这类自己直推的容器不归它管（Pod 上的
# `cogneva.io/logs: self` 把它们挡在外面），它采的是同命名空间里跑第三方镜像的那些
# 容器——库、缓存、向量库、镜像仓库、边车。两者互不依赖：没有 Loki 时采集器
# 推不出去也只会重试，没有采集器时直推那条路照旧。
apiVersion: v1
kind: Service
metadata:
  name: loki
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: loki
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: loki
  ports:
    - name: http
      port: 3100
      targetPort: http
      protocol: TCP
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: loki-config
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: loki
data:
  loki.yaml: |
    auth_enabled: false

    server:
      http_listen_port: 3100
      grpc_listen_port: 9096
      log_level: warn

    common:
      instance_addr: 127.0.0.1
      path_prefix: /data/loki
      storage:
        filesystem:
          chunks_directory: /data/loki/chunks
          rules_directory: /data/loki/rules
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

    storage_config:
      tsdb_shipper:
        active_index_directory: /data/loki/tsdb-index
        cache_location: /data/loki/tsdb-cache
      filesystem:
        directory: /data/loki/chunks

    limits_config:
      retention_period: 168h
      max_query_series: 500
      ingestion_rate_mb: 10
      ingestion_burst_size_mb: 20
      allow_structured_metadata: true

    compactor:
      working_directory: /data/loki/compactor
      retention_enabled: true
      delete_request_store: filesystem
      compaction_interval: 10m
---
apiVersion: apps/v1
kind: StatefulSet
metadata:
  name: loki
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: loki
spec:
  serviceName: loki
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: loki
  template:
    metadata:
      labels:
        app.kubernetes.io/name: loki
        app.kubernetes.io/part-of: cog-observability
    spec:
      securityContext:
        fsGroup: 10001
        runAsUser: 10001
        runAsNonRoot: true
      containers:
        - name: loki
          image: grafana/loki:3.4.1
          imagePullPolicy: IfNotPresent
          args:
            - "-config.file=/etc/loki/loki.yaml"
          ports:
            - name: http
              containerPort: 3100
              protocol: TCP
            - name: grpc
              containerPort: 9096
              protocol: TCP
          volumeMounts:
            - name: config
              mountPath: /etc/loki
            - name: data
              mountPath: /data
          # 探针预算显式给出：kubelet 对 timeoutSeconds 默认 1 秒、failureThreshold 默认 3 次，
          # 省略就等于按空闲节点取值。共址构建把节点 load 拉到 20+ 时，连 3 秒的上限都被击穿过
          # （redis 探针曾因此被判死重启），默认的 1 秒会把好好的 Pod 判死。
          readinessProbe:
            httpGet:
              path: /ready
              port: http
            initialDelaySeconds: 30
            periodSeconds: 10
            timeoutSeconds: 10
            failureThreshold: 6
          livenessProbe:
            httpGet:
              path: /ready
              port: http
            initialDelaySeconds: 45
            periodSeconds: 20
            timeoutSeconds: 10
            failureThreshold: 5
          # 请求按最小给：滚动更新要留出一个 Pod 的余量，而这个后端的工作集远在 2Gi 上限
          # 之下（实测工作集/上限比值排不进全体容器的前十四）。这里原本写着"单节点可支配
          # 内存本就紧"——那是 4C/7.5G 旧机的读数，换成 24C/62GiB 之后节点请求量只有
          # 7.6GiB，那句话已经被证伪；上限 2Gi 继续兜住查询突发。
          resources:
            requests:
              cpu: 100m
              memory: 256Mi
            limits:
              cpu: 1000m
              memory: 2Gi
      volumes:
        - name: config
          configMap:
            name: loki-config
  volumeClaimTemplates:
    - metadata:
        name: data
      spec:
        accessModes:
          - ReadWriteOnce
        resources:
          requests:
            storage: 50Gi
"#,
    },
    ObservabilityFile {
        path: r#"manifests/11-podmonitor-redis.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# PodMonitor — 抓 redis Pod 上那个只做 textfile 采集的 node-exporter 边车。
#
# 为什么要多一跳：AOF 修复是一次性 init 容器的结论（"这次启动放弃了多少字节、
# 有没有看不懂的布局"），redis-server 本身没有任何 metrics 端点，容器日志也没有
# 任何采集管道（Loki 只收网关直推的那一份）。于是结论写在 Pod 内的 emptyDir 上、
# 由边车当 textfile 目录对外提供，是唯一能被抓到的形态。
#
# 按 Pod 抓、不经 Service：这份读数是 Pod 级事实，没有值得为之建 Service 的
# 服务面（与 04/05 抓主应用、08 抓网关不同，那些是常驻的指标端点）。
# 端口名必须与 redis StatefulSet 里边车声明的端口名一致——两侧写同一个名字就
# 会漂移，所以 aof-repair-wiring 判据按清单里声明的端口名核对这一份（抓一个
# 没人提供的端口，等于这份读数在每条查询里都不存在，而"不存在"看起来和
# "没发生"一样）。
#
# 这份读数的采集面本身也有判据看着：cogneva_workload_metrics_unscraped 数的是
# "跑着但没被抓的 cogneva 镜像容器"，init 容器算进去、被抓目标也算进去，所以
# 本 PodMonitor 一旦没被应用（或端口名改错），那条既有告警会报出来。
apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: redis-aof-report
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: redis
      app.kubernetes.io/component: message-queue
  podMetricsEndpoints:
    - port: aof-metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/12-stack-convergence-rbac.yaml"#,
        contents: r#"# 授权面：让集群内的收敛循环（部署器 Pod，SA cogneva-evolution）能把本目录
# 已交付的清单 apply 回 monitoring。这个文件**只能由安装期交付**——收敛循环
# 按构造不应用 Role/RoleBinding（一份清单能给自己长权限，就等于权限可以自我
# 扩张），所以它出现在这里、由 install.sh 应用，而循环读它只读到一条「授权面，
# 不交付」的日志。
#
# 授权范围刻意等于「本目录交付面 union」：monitors（抓取目标）、configmaps
# （Grafana 面板、Loki 与采集器的配置）、serviceaccounts（工作负载自己的身份）、
# services / statefulsets（两个日志与明细后端）、deployments（可达性探针本体——它
# 没有需要保留下来的状态，用 Deployment 而不是 StatefulSet 才是诚实的形状）、
# daemonsets（节点级日志采集器：每节点一个，没有需要保留的状态）、ingresses
# （对外入口）、scrapeconfigs（宿主读数生产者的抓取目标）、resourcequotas /
# limitranges（01-namespace.yaml 一起交付的命名空间配额与默认限制）。
# 没有 delete：收敛面没有删除路径，缺了它等于把
# 「删掉一个对象」这件事从循环的能力面里拿掉。Role 自身命名空间有界，管不到
# cogneva 命名空间里的任何东西。
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: cogneva-stack-convergence
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: stack-convergence
rules:
  - apiGroups: [""]
    # resourcequotas / limitranges 是本目录里 01-namespace.yaml 一起交付的两件：
    # 命名空间的对象数上限与默认资源限制。它们属于 core 组，忘了给就等于每轮
    # 报一次「权限被拒」，而配额那一半在面板上看起来一直没被收敛过。
    resources: ["configmaps", "services", "serviceaccounts", "resourcequotas", "limitranges"]
    verbs: ["get", "list", "watch", "create", "patch", "update"]
  - apiGroups: ["apps"]
    resources: ["statefulsets", "deployments", "daemonsets"]
    verbs: ["get", "list", "watch", "create", "patch", "update"]
  - apiGroups: ["networking.k8s.io"]
    resources: ["ingresses"]
    verbs: ["get", "list", "watch", "create", "patch", "update"]
  - apiGroups: ["monitoring.coreos.com"]
    resources: ["servicemonitors", "podmonitors", "scrapeconfigs", "prometheusrules"]
    verbs: ["get", "list", "watch", "create", "patch", "update"]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata:
  name: cogneva-stack-convergence
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: stack-convergence
subjects:
  # 跨命名空间引用：主体是 cogneva 里的 SA，授权面留在这个 Role 自己的
  # 命名空间里。
  - kind: ServiceAccount
    name: cogneva-evolution
    namespace: cogneva
roleRef:
  kind: Role
  name: cogneva-stack-convergence
  apiGroup: rbac.authorization.k8s.io
"#,
    },
    ObservabilityFile {
        path: r#"manifests/13-scrapeconfig-host-readings.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 宿主侧各面读数的抓取目标：一个进程、一个端口，面由登记表
# （`scripts/data/host-readings.tsv`）决定，不按面各开一条。
#
# 生产者是宿主侧的一个 systemd 单元，不在集群里、也不在镜像里：它读的正是「镜像有没有
# 换上来」，做进镜像就等于让它等它自己报告的那次滚动。所以目标只能按**节点**发现，
# 再用 install.sh 打的 `cogneva.io/host-producer=true` 选出那台装了生产者的机器。
apiVersion: monitoring.coreos.com/v1alpha1
kind: ScrapeConfig
metadata:
  name: cogneva-host-readings
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  jobName: cogneva-host-readings
  kubernetesSDConfigs:
    - role: Node
  relabelings:
    # 只有装了宿主读数生产者的节点才抓：没打标的节点上没有这个端口。
    - action: keep
      sourceLabels: [__meta_kubernetes_node_label_cogneva_io_host_producer]
      regex: "true"
    - action: replace
      sourceLabels: [__meta_kubernetes_node_address_InternalIP]
      targetLabel: __address__
      regex: (.+)
      replacement: $1:9464
    - sourceLabels: [__meta_kubernetes_node_name]
      targetLabel: node
  scrapeInterval: 60s
  scrapeTimeout: 30s
"#,
    },
    ObservabilityFile {
        path: r#"manifests/15-prometheusrule-host-readings.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 规则的 for: 是判据必须持续的时间；删掉即一次抓取就报警（噪声），由评估周期（抓取间隔）这条约定兜住；resources/limits 由集群自身的调度约定给定
# 宿主读数通道自己的三条告警。
#
# 为什么需要：把各面的生产者并到一个端点之后，`up` 只答聚合器还在不在，某一面的生产者
# 死掉时它的序列会停在最后一次的值上，看上去仍然新鲜——这正是「落地≠生效」自己的病。
# 生产者每拍自报的两条判活（`host_reading_producer_up`、`host_reading_producer_unreadable`）
# 因此需要有人读，而且**必须分成两条告警**：一条是「生产者坏了」，一条是「它跑得成但输入
# 读不到」。合成一条的话，脚本崩了与账本文件没生成会被当成同一件事，而修法完全不同。
#
# 第三条盯通道本身：整个单元死了，上面两条都无从触发——没有样本就没有告警，
# 这正是「缺席不会告警」的经典形状，所以通道要单独判 `up`。
#
# 每条规则都带 `cogneva_io_managed: "true"`：这份文件里的告警由 Prometheus 自己
# 求值，而这一档没有 Alertmanager，求值出来只有 `ALERTS` 那一面看得见。平台进程每拍
# 把带这个标签的 firing 告警抄进 `alerts` 表（`observability.infra_watch.mirror_alerts`），
# 告警面读的正是那张表。**摘掉这个标签等于把这条规则从投递名单里摘掉**——它照样会亮，
# 但没有人会被告诉。门在 `observability_alert_rule_contract_test`：
# `every_manifest_alert_is_marked_for_the_mirror`。
#
# 每条规则还带 `cogneva_io_face`：这条规则判的是**哪个面**的事，值取面主表里的面名原样。
# 标签随告警行整份流进 `alerts.labels`，所以「这一行响了该谁动」在行上就答得出来，不需要
# 第二张「规则 → 面」的连接表——那玩意儿加规则的人永远不记得去补，缺的形态还是「新规则
# 永远没有面」，而且在表上看不出来。面主换了不用改任何一条规则：这一跳是「规则 → 面」，
# 而「面 → 人」由读取方在面主表上 join。
#
# 为什么把这一格当成投递的一部分而不是文档里的说明：告警链的五环里，前四环（读数、产出者、
# 消费者、判据）都有机器可读的答案，只有第五环「归谁」没有。2026-10-23 实测：表里正 firing
# 十一行、`acknowledged_at` 全空、最老一行开了 5550 分钟，而 `last_seen_at` 都在半分钟内——
# 写者还在看，是人没看。缺的不是一个提醒，是「该谁看」这个问题在系统里根本没有答案。
#
# 门在 `deploy/scripts/check-alert-rule-faces.sh`：带 `cogneva_io_managed` 的规则缺面即红。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-host-readings
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-host-readings
      rules:
        # 生产者死了：它在窗口内每一拍都没跑成（崩溃、脚本不在），**不含撞上限的**。
        # 10 分钟＝十拍，够长到不会被一次重装或一次换机器误报。
        #
        # `up == 0` 一直是两种成因同形：生产者自己崩了，与聚合器把这一拍的预算算短了、
        # 它跑到一半被 `timeout` 收走。后者的退出码与崩溃逐字相同，**只有聚合器知道**
        # 自己按下过那个上限，所以由它另发一格 `host_reading_producer_capped`。这里用
        # `unless` 把它让给下一条规则：两种成因修法相反（改生产者 / 改调度或上限），
        # 合成一条消息就会把一半的人送到错的地方去修。
        #
        # `unless` 而不是 `and ... == 0`：那一格缺席时（老端点、或这一拍还没发）本条要
        # 照旧按「崩了」报。用 `and` 的话，缺席会让这条规则对那个生产者**永远沉默**——
        # 一个用来分辨成因的标签，不该有能力关掉主判据。
        - alert: CognevaHostReadingProducerDown
          expr: host_reading_producer_up == 0 unless on(producer) host_reading_producer_capped == 1
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数生产者 {{ $labels.producer }} 没跑成"
            description: "它每拍都崩溃或脚本不在；这一面的序列停在最后一次的值上，不能当当前读数用。撞上限的那一种不走这条，见 `CognevaHostReadingProducerCapped`。"

        # 撞到聚合器自己给的那一拍预算：生产者没崩，是这一拍跑不完它。2026-10-30 实测，
        # 五十个生产者串行跑一拍要 2 分 14 秒，排在后半段的几个起跑时机器已被同一批
        # 生产者压满，于是每拍都撞上 30 秒上限。它与「崩了」必须分成两条：修一个生产者
        # 的代码，与改这一拍的调度/上限，是两件不同的事，而退出码看不出这个区别。
        - alert: CognevaHostReadingProducerCapped
          expr: host_reading_producer_capped == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数生产者 {{ $labels.producer }} 每拍都撞上限"
            description: "它没崩，是这一拍的时间不够它跑完：先看它单独跑要多久，再看这一拍的并发与上限。持续撞上限意味着这一格读数一直在报「没跑成」，而真正的病在调度。"

        # 生产者活着但读不到输入：它这一拍一条序列都没发。这不是生产者坏了，是上游
        # （账本、集群、仓库）读不到——修的位置完全不同。
        - alert: CognevaHostReadingProducerUnreadable
          expr: host_reading_producer_unreadable == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数生产者 {{ $labels.producer }} 读不到输入"
            description: "它跑得成，但没有发出任何序列：上游读不到，别去改生产者的代码。"

        # 读数有了判据、抓取面上却一条序列都没有。这一格与上面两条不同：那两条
        # 判的是「宿主脚本跑没跑成」，这一条判的是「读数点名的指标，抓取面上一
        # 条样本都没有」——对象在、配置也在，就是没人发。面板上它是一条空白，
        # 空白与「一切正常」同形，所以必须由规则替它喊。
        - alert: CognevaReadingProducerAbsent
          expr: reading_producer_absent > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条读数在抓取面上没有生产者"
            description: "`reading_producer_missing` 按读数 id 与指标名点名是哪几条。修法是给它接一条抓取（或把读数指到一条真有生产者的指标上），不是改这条规则。"

        # 整条通道死了：上面两条都没有样本可判，所以这里必单独判 `up`。
        - alert: CognevaHostReadingsEndpointDown
          expr: up{job="cogneva-host-readings"} == 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数端点抓不到"
            description: "所有宿主侧面读数同时停更；十环与落地≠生效会各自退化成 absent，而不是变绿。"

        # 上面几条判的都是「某一拍跑没跑成」，判不了**这一拍比它声明的周期慢了多久**。
        # 2026-10-30 实测：一拍串行跑五十个生产者要 2 分 14 秒，而这台端点的周期写着
        # 60 秒——通道照常回一份完整、合法、只是更旧的表，抓取侧看不出任何异常，
        # 四条规则一条都不亮。慢不等于死：`up` 是 1，每个 `producer_up` 也是 1。
        #
        # 两边都从端点自己发：`beat_seconds` 是上一拍的实测耗时，`beat_period_seconds`
        # 是它声明的周期。别把 60 写进表达式——周期可配，写死的界迟早会与真的周期分家，
        # 而分家的方向恰好是「周期被调大之后这条规则还在按 60 秒发火」。
        - alert: CognevaHostReadingsBeatOverBudget
          expr: host_reading_beat_seconds > host_reading_beat_period_seconds
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数一拍 {{ $value }} 秒，超过它自己声明的周期"
            description: "通道还活着、每条生产者都跑成了，但整条通道发不出新数：它按「一拍耗时」的节奏在发，而抓取侧以为那是 60 秒一拍。修的是拍长（生产者并发或单个生产者太慢），不是这条规则。"

        # 上一条判「慢」，这一条判「停」。两者不能合成一条：刷新线程卡死时没有任何一拍
        # 完成，`beat_seconds` 就冻在最后一个健康值上——那条规则**永远不亮**，而端点还在
        # 回一份每一格都写着「正常」的旧表。只有按抓取时刻算的年龄会往上涨。
        #
        # 两倍周期是给抖动留的：「一拍跑完才写、写完立刻算下一拍」这条自定拍的循环里，
        # 抓取时刻落在两次写之间的任意位置，健康时年龄最大就接近一个周期。
        - alert: CognevaHostReadingsServedStale
          expr: host_reading_served_age_seconds > 2 * host_reading_beat_period_seconds
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主读数端点回的表已经 {{ $value }} 秒没更新"
            description: "端点进程还在、表也合法，但那份表比两拍还旧：刷新线程停了或卡住了。它里面的每一格都写着出事之前的判词——这个形状没有任何一条别的规则认得出。"

    # 上面三条判的是「生产者这一拍跑没跑成」。有一类生产者能在上游停更之后
    # 继续每一拍都跑成：它读的是一份「每拍追加一行」的归档，最后一行永远停在
    # 生前那次判词上。beat 停了以后没有谁写「我停了」，于是 `producer_up` 仍是 1、
    # 判词仍是 `aligned`、输入也读得到——三条规则一条都不会亮，只有最后一行的时间
    # 在往后退。这类「停产」只能按年龄判。
    #
    # 阈值按各自节拍推，而且节拍由生产者发布、不写在这里：两个来源一个 30 分钟一拍、
    # 一个 6 小时一拍，写一个常数要么把慢的那个判成永远在响，要么让快的那个消失一天也
    # 不喊。周期序列缺席时这条规则对那个来源**恒哑**，所以它旁边单立了一条报缺席的规则
    # ——与「从来没有发生过」同一种病：不许用一个默认值把两种状态压成一个。
    - name: cogneva-credential-surface
      rules:
        - alert: CognevaHostCredentialSurfaceStale
          expr: |
            cogneva_host_credential_surface_age_seconds
              > 6 * cogneva_host_credential_surface_period_seconds
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: warning
          annotations:
            summary: "{{ $labels.source }} 侧的凭证面核对停了，最后一条判词是 {{ $value | humanizeDuration }} 以前"
            description: "归档最后一行仍是生前那次判词，所以判词序列看上去一直是 aligned。界是周期序列的 6 倍（现网约 3 小时／36 小时），周期由驱动这一拍的 timer 自己声明。查 `systemctl --user list-timers 'cogneva-*-credential-surface*'`。"

        # 上一条的分母缺席时它自己不响：`aging > 6 * 周期` 在周期那条序列不存在时判不出来。
        # 这正是「恒哑」的形状——一条规则看过去一切正常，而它根本没在判。周期读不出来的原因
        # 通常是 timer 没装（手工跑的机器）或单元名变了，修法在上一条的界之外。
        #
        # 左半边是「这一面在这一拍确实有数据」（`measured == 1`），不是裸 `absent(周期)`：
        # 这台机器上根本没有宿主读数通道时，两条序列都不存在，裸 absent 会每台这样的机器从
        # 装上那天起恒响——而那不叫「读不出节拍」，叫「这一面不在这台机器上」。同组另外几条
        # 对「没有这个目标」都是沉默的（`up{job=…} == 0` 在没有目标时同样为空），这一条跟它们
        # 保持同一种沉默，只在「有判词、却算不出它多久以前」时说话。
        - alert: CognevaHostCredentialSurfaceCadenceUnknown
          expr: |
            cogneva_host_credential_surface_measured == 1
              unless on(source) cogneva_host_credential_surface_period_seconds
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: warning
          annotations:
            summary: "{{ $labels.source }} 侧读不出节拍，「停了多久」这一条对它判不了"
            description: "判停摆的界是「6 × 周期」，周期来自 timer 的声明。单位不存在、单元名变了、或 systemd-analyze 不可用时这一格缺席。查 `systemctl --user cat cogneva-*-credential-surface*.timer`。"

        # 上一条要「有年龄序列」才判得了：从没跑成过时生产者只发 measured=0、不发年龄，
        # 缺席不会告警。它和「停掉」修法不同——这里是归档不在或只有表头（查单元里的
        # 路径与登记表），那边是定时器停了（查 timer）。两种成因在读数面上都表现为
        # 「没有新判词」，坍成同一个 0 就分不出该去修哪边。
        - alert: CognevaHostCredentialSurfaceNeverRan
          expr: cogneva_host_credential_surface_measured == 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: warning
          annotations:
            summary: "{{ $labels.source }} 侧的凭证面核对从没跑过"
            description: "归档不存在或只有表头：先查单元里的路径与登记表，不要先怀疑定时器。"

        # 上面四条判的都是「这一拍跑了没有、跑成没有」。这一条判的是跑成的那些拍**说了什么**：
        # 生产者把判词拆成三个互不重叠的状态（aligned / drift / unreadable），而 drift 这一格
        # 此前在读数面上有值、没有任何人读——判词序列是给告警用的，不是给 `tail` 用的。
        # 宿主上哪个单元伸手碰了没登记的凭证，只有这一条会喊；它的退出码进了 `--failed`，
        # 而这里没有 systemd 收集器，`--failed` 本身到不了这一面。
        - alert: CognevaHostCredentialSurfaceDrift
          expr: |
            cogneva_host_credential_surface_aligned == 0
              and on(source) cogneva_host_credential_surface_measured == 1
              and on(source) cogneva_host_credential_surface_unreadable == 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: warning
          annotations:
            summary: "{{ $labels.source }} 侧的凭证面与登记表不一致"
            description: "门判了、判成不一致：单元里有未登记的凭证指令、登记表点名了不存在的单元、或文件权限与登记表不符。跑 `bash deploy/scripts/check-host-credential-surface.sh . --live` 看逐条点名。"

        # 「没判成」与「判成了不一致」修法完全相反：读不到是快照／门／依赖的问题，不一致是
        # 登记表与单元的问题。合成一条的话，有人会去改登记表，把一个根本没跑起来的检查改绿。
        - alert: CognevaHostCredentialSurfaceUnreadable
          expr: cogneva_host_credential_surface_unreadable == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: warning
          annotations:
            summary: "{{ $labels.source }} 侧的凭证面核对没读成，这一面当前没有判词"
            description: "门自己出错、快照建不出来、或 systemctl 探针失败。这一面判的是「宿主上哪些进程碰得到凭证」，没读成不等于没事。"

    # 业务工作负载连库用的角色，超权位有没有回来。
    #
    # 为什么单独成组：换角色的那件事做完了，而它最要紧的一条——「不许有工作负载拿带超权位
    # 的角色连库」——在读数面上只有值、没有读者。判词一早就在序列里，读过它的只有 operator
    # 表里的一行字，而那一行不会在某个工作负载被切回超权角色时喊。做完了的收尾要有一条规则
    # 看着它别再退回去，否则「做过」与「一直那样」在告警面上同形。
    #
    # 超权位本身收不掉（bootstrap 角色，PostgreSQL 16 不许改），所以这条规则判的是**谁在
    # 连它**，不是「这台实例有没有超权角色」——后者恒为真，拿它判就是一条常红告警。
    # 判 `..._unplanned` 而不是 `..._superuser`：这个面和预案机制还有下一个真的需要超权的
    # 腿的可能，拿总数判会让规则在一条按设计认领过的腿上继续红，常红等于没有。
    # `planned` 那一格是预案认领的数量；预案写过时（点名了已改名或已不存在的工作负载）只让
    # 这一格更严，不单独报警——把预案失效也报出来，会让人在两个修法之间选错一个。
    - name: cogneva-db-role
      rules:
        - alert: CognevaWorkloadDatabaseRoleOverPrivileged
          expr: cogneva_db_role_workload_roles_superuser_unplanned > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "安全与凭证"
            severity: critical
          annotations:
            summary: "有 {{ $value }} 个业务工作负载在用的数据库角色带超权位"
            description: "跑 `bash scripts/host/cogneva-db-role-privilege-reading.sh` 逐条点名 `cogneva_db_role_over_privileged{role=…}=1`。要回答的是「这个角色被哪些工作负载用、该不该用」：把那个工作负载切回受限角色（业务是 `cog_app`，备份演练是 `cog_backup`）；它确需另一个角色时，建一个只带它用得上的权限的受限角色、写进角色引导脚本，别复位到超权。只有按设计确需超权时，才把「工作负载=角色」写进 `COGNEVA_DB_ROLE_EXEMPT` 预案，让这一格从 unplanned 落回 planned。别去改判词：判词这就是它该有的样子。"

    # 持久化存储面：最近一份**已完成**的备份包是谁写的。
    #
    # 为什么单独成组：备份面此前所有的判据都只读「跑成没跑成」与「演练多旧」，没有一条读
    # 属主。2026-10-20 实测现网：卷根 `drwx------ root root`、最新包 `0:0`/`0600`——包在
    # 那儿，但以应用用户（1001）的身份恢复时连 `ls` 都读不到。这不是备份失败，是恢复那天
    # 才会暴露的失败，所以它必须有一条自己的规则。
    - name: cogneva-backup-package
      rules:
        # 属主不对：包是恢复唯一能读的东西，属主决定「谁能读」。属主 0 一律算错——
        # 平台按 1001 跑，写成 root 的包在恢复时要么读不到，要么得提权和它一起跑。
        - alert: CognevaBackupPackageOwnerWrong
          expr: cogneva_backup_package_owner_uid != 1001
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "持久化存储"
            severity: warning
          annotations:
            summary: "最新一份已完成的备份包属主是 {{ $value }}，不是 1001"
            description: "跑 `bash scripts/host/cogneva-backup-package-owner-reading.sh` 看包名与大小；修法是让备份写端以 1001 落盘（或写完 chown），不是在恢复端提权绕过去。"

        # 读不到：账本或卷问不出来。它与「没有包」修法相反——这一格去修读取路径。
        - alert: CognevaBackupPackageUnreadable
          expr: cogneva_backup_package_reading_state{state="unreadable"} == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "持久化存储"
            severity: warning
          annotations:
            summary: "备份包属主这一读数读不到（账本或卷问不出来）"
            description: "这一跑什么都没量。先看 postgres-0 能不能 `psql -c 'select 1'`，再看 PVC 的宿主路径在不在。"

        # 没有包：账本里没有一份 outcome=ok 且带包名的备份，或账本点名的包在卷上不存在。
        # 两种情况都意味着「现在没有能恢复的东西」，不是「还没轮到」。
        - alert: CognevaBackupPackageMissing
          expr: cogneva_backup_package_reading_state{state="empty"} == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "持久化存储"
            severity: warning
          annotations:
            summary: "没有一份已完成的备份包可以恢复"
            description: "账本与卷对不上，或备份从没成功过。两条都先看 `bash scripts/host/cogneva-backup-package-owner-reading.sh` 印的 package= 与原因行。"

        # 包太旧：界沿用持久化面既有的 26 小时（`face-reading-criteria.tsv` 里演练那条同值），
        # 不为这条规则另拍一个数——同一个问题用同一个界，改的时候一起改。
        - alert: CognevaBackupPackageStale
          expr: cogneva_backup_package_age_seconds > 93600
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "持久化存储"
            severity: warning
          annotations:
            summary: "最新一份已完成的备份包已经 {{ $value }} 秒（超过 26 小时）"
            description: "备份定时器没跑、跑失败、或写完了没记账。先看 `cogneva-backup` CronJob 最近的 Job 与 `backup_runs` 最后一行。"

    # 根盘到刹车触发线还有多久。这条线**只能**由宿主自己算：刹车（`host-target-gc`，每 30
    # 分钟一拍）判定用的是 `df` 的 Use%，分母是 used+avail、不含 root 保留块；而
    # node-exporter 的 `1 - avail/size` 分母含保留块。两把尺子的差就是保留块在 size 里的
    # 份额（ext4/xfs 默认 5%，随文件系统类型与 `tune2fs -m` 的设定而变）——它不是常数，
    # 所以按 size 解出来的触发线离刹车真正动手的位置有多远，随每台机器的保留比例变化，
    # 「还有几天」被读短的幅度也随之变化。在 Prometheus 里再算一遍就要么挑一把尺子去逼近
    # 另一把、要么把触发线落错位置。所以规则只读宿主已经算好的天数，不在这里重算。
    - name: cogneva-host-disk-runway
      rules:
        - alert: CognevaHostDiskRunwayShort
          expr: min by (mountpoint) (disk_trend_days_to_trigger_margin) < 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "{{ $labels.mountpoint }} 到构建缓存刹车触发线的余量已经是 {{ $value }} 天（负数＝不够提前期）"
            description: "余量＝宿主算出的「到触发线还剩几天」减去宿主公布的提前期（`disk_trend_trigger_lead_days`），小于 0 就是不够提前量了。提前期是策略输入、不是这里该写死的数：它随「腾地方要多久」变，所以由宿主公布、这条规则只跟 0 比。刹车的触发线在 df 那把尺子上（见宿主读数里的 `used_pct_brake`），触发之后它会开始删构建缓存，所以这条告警给出的是「准备为人腾地方」的提前量，不是「盘要满了」。要看是谁在吃：`bash scripts/host/cogneva-host-footprint-trend-reading.sh`。"

        # 上一条的分母缺席时它自己不响：触发线读不出来（free 序列缺席）就没有
        # `disk_trend_days_to_trigger`，于是「读不出来」与「还有很久」同形。
        # 这一条单独报那一态。整条生产者死掉不在射程内——那由
        # CognevaHostReadingProducerDown 按 producer 名报。
        - alert: CognevaHostDiskTriggerLineUnreadable
          expr: min(disk_trend_trigger_line_readable) == 0
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "根盘的刹车触发线读不出来（缺 free 序列）"
            description: "free 与 avail 差的是 root 保留块；缺了它触发线落不到刹车那把尺子上。查 node-exporter 的 filesystem collector 是否还在发 node_filesystem_free_bytes。"

    # 刹车本身（`host-target-gc`，每 30 分钟一拍的那个回收器）的读数。
    #
    # 为什么单独成组：上面 `cogneva-host-disk-runway` 判的是**盘**往哪走，它答不了
    # 「刹车还在不在踩」。回收器每拍把判词写进 `~/.local/state/cogneva/target-gc.json`，
    # 而那份文件曾经只进 journal、不进读数面——于是三种坏法在 Prometheus 里逐字同形，
    # 都是一条序列也没有：
    #   · timer 停了：脚本不再跑，盘照涨，runway 报的是盘（它说得对，但说不出刹车停了）；
    #   · 跑了但拒绝动手：脚本身份立不住（被改过／不在仓库里）或有进程读不到，两条都
    #     fail-closed 地不删——安全方向对，代价是「什么都没回收」；
    #   · 跑了、每一档都走完，盘仍在地板之上：缓存不是原因。
    # 三条的修法完全不同，所以三条分开，不合并成一个布尔。
    #
    # 阈值一律从生产者发布的周期推（界是「几倍周期」）；周期量不出来时 Stale 那条对它
    # 恒哑，所以旁边单立一条报缺席——与凭证面那组同一个理由。
    - name: cogneva-host-target-gc
      rules:
        - alert: CognevaHostTargetGcStale
          expr: |
            cogneva_host_target_gc_age_seconds
              > 6 * cogneva_host_target_gc_period_seconds
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "宿主构建缓存回收器停了，最后一次运行是 {{ $value | humanizeDuration }} 以前"
            description: "状态文件停在生前那一拍的判词上，所以 outcome 看上去仍然正常。界是周期序列的 6 倍（现网约 3 小时）。查 `systemctl --user list-timers cogneva-host-target-gc.timer` 与 `systemctl --user status cogneva-host-target-gc.service`；盘照涨而刹车没跑，最后一段只能靠 runway 那条提前量兜。"

        # 上一条的分母缺席时它自己不响（`age > 6 * 周期` 在没有周期序列时判不出来）。
        # 左半边仍是「这一拍确实有数据」：这台机器上根本没装宿主读数通道时两条序列都不在，
        # 裸 absent 会从装上那天起恒响——那不叫读不出节拍，叫这一面不在这台机器上。
        # `on()` 空集是刻意的：两侧都不带标签，连接键就是「没有键」；将来谁给其中一侧
        # 加了标签，这一行就必须跟着改，写成裸 `unless` 会把那种错藏起来。
        - alert: CognevaHostTargetGcCadenceUnknown
          expr: |
            cogneva_host_target_gc_measured == 1
              unless on() cogneva_host_target_gc_period_seconds
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "读不出回收器的节拍，「它停了多久」这一条判不了"
            description: "界是「6 × 周期」，周期来自 timer 自己的声明（`systemd-analyze calendar`）。单元名变了、timer 没装、或 systemd-analyze 不可用时这一格缺席。查 `systemctl --user cat cogneva-host-target-gc.timer`。"

        # 从没跑成过：生产者只发 measured=0、不发年龄，缺席不会告警。与「停掉」修法不同——
        # 这里是状态文件不在（查单元里的路径与有没有装过），那边是定时器停了（查 timer）。
        - alert: CognevaHostTargetGcNeverRan
          expr: cogneva_host_target_gc_measured == 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "宿主构建缓存回收器从没跑成过一拍照"
            description: "状态文件不在：先看 `systemctl --user status cogneva-host-target-gc.timer` 与 `deploy/scripts/install-host-target-gc.sh` 有没有在这台机器上跑过，不要先怀疑盘。"

        # 身份立不住：脚本被改过、不在仓库里、或 git 读不出来，它一律不释放（删除不可撤销，
        # 而磁盘等一次提交只要几分钟）。这种运行写出的 outcome 可能是 below_trigger，只看
        # 结局的话与健康逐字同形——所以按身份这一格单独判。
        - alert: CognevaHostTargetGcScriptUnverified
          expr: cogneva_host_target_gc_script_committed == 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "回收器跑的那份脚本不是 HEAD 里的那一份，它拒绝释放任何缓存"
            description: "检出的工作树上有未提交的改动，或有文件被换掉了。回收器比的是 blob 逐字节相等；提交或还原 `deploy/scripts/host-target-gc.sh` 之后下一拍恢复。读数里的 `rev` / `rev_state` 就是它给自己算的身份。"

        # 有进程是「我们的」但读不到属主或工作目录：整轮一个字节都不删（fail-closed）。
        # 与上一条不同——那边是脚本的身份，这边是**进程**的身份，修法在权限上。
        - alert: CognevaHostTargetGcProbeFailed
          expr: cogneva_host_target_gc_outcome{outcome="probe_failed"} == 1
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "有进程读不到属主／工作目录，回收器整轮不释放"
            description: "它判断某棵树是不是被占着时必须认得占着它的进程；认不出就不动（删除不可撤销）。journal 里那一行会点名是哪个 pid、读不到的是什么。"

        # 便宜的三档都走完、盘仍在地板之上。三种来路，修法各不相同，所以它与上两条分开：
        # 真的有东西在吃盘；破坏性那一档被推迟到了 85%；或者**这一趟根本没轮到大树**——
        # 唯一值得回收的那棵正被某人的 cargo 写着，回收器按契约不动它。第三种最容易被
        # 读成第一种（读数是同一行 `floor_unreachable`），而它的修法是「等树空下来再跑一趟」，
        # 不是去查谁在吃盘。`cogneva_host_target_gc_left_alone` 就是分这第三种的那一格。
        - alert: CognevaHostTargetGcFloorUnreachable
          expr: cogneva_host_target_gc_outcome{outcome="floor_unreachable"} == 1
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "构建缓存已经放到地板之上仍回不去"
            description: "先看 `cogneva_host_target_gc_left_alone`：大于 0 说明这一趟被构建挡在树外、缓存是不是原因还没人知道，等树空下来再跑一趟；它是 `NaN` 也是同一句——那一趟在触发线以下、或在枚举候选之前就停了，它没看，不是它看见零棵树被挡。只有它为 0，才按下面两条判——journal 那一行会说是「缓存不是原因」还是「破坏性的一档被推迟到了 85%」。看谁在吃：`bash scripts/host/cogneva-host-footprint-trend-reading.sh`。"

        # 「等树空下来」这条劝告在这台机器上可能永远没法照做：四个会话共写一棵树，几乎每一拍
        # 都撞上构建。于是上一条会永远响着、而它给的下一步永远做不到——**照做不了的劝告与没人看
        # 的面板是同一件事**。这一条只问一件事：连续六个小时（十二拍）里，每一趟都够得到触发线、
        # 又都被我们自己的构建挡在树外。它的动作与上一条不同：不是再查一次谁在吃盘，而是决定
        # 「把这棵树的某些档从构建豁免里拿出来」或者「给回收留一个空窗」。
        #
        # 判据为什么只用 `> 0` 就够：候选人只在地板之上才枚举，所以这一格有正数本身就意味着那一趟
        # 在触发线之上走过一遍；而没看的那趟印 `NaN`（触发线以下、或枚举之前就停了），`NaN > 0`
        # 恒假，一拍没有结果就把连续段打断——一次没看过的运行不该被算进「连续六小时都被挡住」。
        # 观察这一格的另一半用 `isnan()`：`NaN` 是「有这一格、但这一趟没有数」，与「整条序列缺席」
        # （老聚合器、老数据）不同，也不该与 0 混同。
        #
        # 写者死了怎么办：这一格由回收器那一拍写出来，写者一停，Prometheus 拿到的就是最后一拍的
        # 那份值，既不更新也不消失。两个方向都已经被别的规则接住，所以这里不再自带伴生钟——
        # 冻结在 **0**（或整格没有）时本规则安静，但「谁都没在量」由同组的
        # `CognevaHostReadingProducerDown{producer="target_gc"}` 与 `CognevaHostTargetGcStale`
        # 分别按「生产者这一拍没跑成」与「状态文件不再变新」报；冻结在 **正数** 时本规则会一直响，
        # 而它旁边那两条同时也在响，读的人先看到「写者死了」，不会把一条停更的数字当成今天的事实。
        # 换句话说：这条规则只在写者活着时有意义，而写者活着与否不是它自己判的。
        - alert: CognevaHostTargetGcLockedOutByBuilders
          expr: cogneva_host_target_gc_left_alone > 0
          for: 6h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源泄漏与长稳"
            severity: warning
          annotations:
            summary: "连续六小时的每一趟回收都被我们自己的构建挡在树外"
            description: "上一小时的劝告是「等树空下来再跑一趟」，这条说它没做到：十二拍里没有一拍够得到那棵值得回收的树。盘还在地板之上、缓存仍未被证明不是原因。两条路选一条：把这棵树里不需要独占的档从构建豁免中拿出来，或者给回收排一个真的空窗。journal 里 `leaving … alone: pid …` 那一行点名了是谁挡着。"

    # NVMe 磨损与硬件健康（`nvme_wear`，宿主侧每拍读一次 SMART log）。
    #
    # 资源账其余每一格问「用掉多少」，只有这一格问「还能用多久」：盘磨到 100% 之前会先变
    # 只读、再 I/O 错误、然后挂在上面的所有卷一起不可用，而磨损没有任何补救动作——清缓存、
    # 删卷、抬配额都退不回这个数，只能提前换盘。node-exporter 的 nvme collector 只发容量
    # 与设备状态，不导出磨损百分比（SMART log 要 ioctl 到控制器字符设备），所以这一格在
    # 别处没有第二份读数。
    #
    # 两条分开：磨到界是**排期换盘**；SMART 自己举手（介质错误 / critical warning）是
    # **立刻换盘**——后者与磨到多少无关，一块用了 12% 的盘也可能已经在掉块。
    #
    # 界不是这里写死的数，而是读数自己导出的余量 `cogneva_host_nvme_wear_headroom_pct`：
    # 界（100 − 提前期天数 × 这块盘的日磨损速率，夹在 [1,99]）减去已用，负数即越界。
    # 写死一个百分比的毛病是它把「还剩多少寿命」与「还要多久到」混成一个数——一块
    # 0.05 %/天的盘在 80% 上还剩 400 天，一块 0.8 %/天的盘在 80% 上只剩 25 天，同一个 80
    # 对后者已经太晚。发余量而不是界本身，是因为余量一个比较就能判：界与已用两条序列做
    # `on(device)` 连接的话，标签集一旦对不上就是静默的空结果，而清单里的连接形状没有门在读。
    - name: cogneva-host-nvme-wear
      rules:
        - alert: CognevaHostNvmeWearHigh
          expr: cogneva_host_nvme_wear_headroom_pct < 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe {{ $labels.device }} 的磨损余量是 {{ $value }}%：按它自己的速率，剩余寿命已不足一个换盘提前期"
            description: "余量 = 界 − 已用，界是 100 减去提前期天数乘这块盘的日磨损速率。2026-10-22 实测这块盘 8%、通电 779 小时 ⇒ 约 0.246 %/天，90 天提前期下界在 77.85%，余量 69.85。来源标签 source 说清界是导出的（derived）、刚上机的退路（default，固定 80）还是人钉的（override），退路不许装作导出的。这个数只会往下走，没有补救动作，只能排期换盘。要知道按当前速率还剩多少天，用余量除以 `cogneva_host_nvme_wear_rate_pct_per_day`。"

        # 「突然变得更快」是另一件事：界回答「还够不够一个提前期」，这一条回答
        # 「这块盘是不是刚换了一种用法」。近 6 小时的写入速率压过它自己一生的平均写入速率
        # 两倍才算，且折成磨损要过 0.1 %/天——否则 8% 的盘多写 1% 就是两倍，天天响。
        # 两条都读**字节**，不读磨损百分比：`percentage_used` 是 1% 的整数颗粒度，6 小时
        # 窗口里进一格 `deriv` 就报约 4 %/天，比任何阈值都高一个数量级 ⇒ 一次进位（不是
        # 载荷变化）就够点着它。2026-10-23 现网正是这么响的：窗口读数 4.40 %/天，同一时刻
        # 按字节计数器只有一生平均的 1.45 倍（实测 2026-10-23：6 小时 1.82 TB/天 vs 一生 1.27 TB/天）。
        # 处置是查谁在猛写（构建缓存 / 镜像库 / 备份），不是换盘：速率回去了就不该换。
        - alert: CognevaHostNvmeWearAccelerating
          expr: |
            (deriv(cogneva_host_nvme_written_bytes_total[6h]) * 86400)
              > (cogneva_host_nvme_written_bytes_per_day * 2)
            and
            (deriv(cogneva_host_nvme_written_bytes_total[6h]) * 86400
              / cogneva_host_nvme_written_bytes_per_day
              * cogneva_host_nvme_wear_rate_pct_per_day) > 0.1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe {{ $labels.device }} 近 6 小时的写入速率是 {{ $value | humanize }}B/天，超过它一生平均的两倍"
            description: "左边是近 6 小时的写入速率（字节/天，来自控制器自己的写入计数器），右边是这块盘一生的平均写入速率 `cogneva_host_nvme_written_bytes_per_day` 的两倍；第二句把窗口速率折成磨损，要求它本身也过 0.1 %/天，否则一块几乎不写的盘多写一兆就是「两倍」。不用 `percentage_used` 判这一格：它只有 1% 的颗粒度，6 小时里进一格就等于 4 %/天，一次进位就能点着这条规则——那不是变快，是计数器的分辨率。突然变快通常是新加了一种写载荷：构建缓存、镜像层、备份落盘。查 `bash scripts/host/cogneva-host-footprint-trend-reading.sh` 与宿主上的写入者；这一格的修法是挪走写载荷，不是换盘——速率降回去就不该换。"

        # 「磨到多少」与「有没有已经坏了」是两件事：介质错误计数只会涨，critical warning
        # 是控制器自己举手。这一格的处置是立刻换，不是排期。
        - alert: CognevaHostNvmeHealthWarning
          expr: |
            cogneva_host_nvme_media_errors_total > 0
              or cogneva_host_nvme_critical_warning > 0
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe {{ $labels.device }} 在报硬件问题（介质错误或 critical warning）"
            description: "`cogneva_host_nvme_media_errors_total` 是 SMART 记到的介质错误数，`cogneva_host_nvme_critical_warning` 是控制器的告警位图——两者都是盘自己说的，与它磨到多少无关。修法是换盘并把卷迁走，不是调参数。读数由宿主侧 `nvme smart-log` 给出：`sudo nvme smart-log /dev/nvme0` 看原文。"

        # 只有「部分盘读不到」落在这里：**全部**读不到时生产者退 3、一条序列都不印，
        # 那一档由 `CognevaHostReadingProducerUnreadable`（producer="nvme_wear"）接住。
        # 少了这一条，一块盘从清单里消失与一块盘健康在别处同形。
        - alert: CognevaHostNvmeUnreadable
          expr: cogneva_host_nvme_devices - cogneva_host_nvme_readable > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 块 NVMe 的 SMART 读不出来，那块盘的磨损没人知道"
            description: "通常是 `sudo -n` 不再免密（宿主读数以普通用户跑，`nvme smart-log` 要 root），或这块盘的控制器节点换了名字。查 `bash scripts/host/cogneva-nvme-wear-reading.sh` 的 stderr，它会点名是哪一块。"

        # 换盘是个**事件**，不是磨损读数上能看出来的一件事：换完之后 percentage_used 从
        # 80 掉回 2，与「这块盘自己好了」逐字同形。所以读数带一个按序列号数的计数，只在
        # 序列号变化时 +1，这一条把那个跳变转成一行可 ack 的告警——换盘的记录面就落在
        # `alerts` 表里（fired → acknowledged → resolved），而不是只活在被换掉的那块盘上。
        # severity 是 info：它记录的是「有人做对了」，不需要谁被叫醒。
        - alert: CognevaHostNvmeReplacementDetected
          expr: increase(cogneva_host_nvme_replacements_total[6h]) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: info
          annotations:
            summary: "NVMe {{ $labels.device }} 位次上换过一块盘"
            description: "`cogneva_host_nvme_replacements_total` 是这块位次上累计换过的盘数（读数按序列号数，第一次见不计）。降下去是换盘，不是盘变好了——磨损只增不减，同一块盘的 percentage_used 不会回落。要记录换的哪块、旧的磨到多少，看这一行告警的起止时间与换盘前的 `cogneva_host_nvme_percentage_used`。"

        # 换盘计数是本族唯一一个**基线在宿主侧的序列**（状态文件按序列号记着每一位次换过几块）。
        # 那个文件被删、被清理脚本扫掉、或换了个用户跑，计数就从 0 重来——而这件事在宿主侧
        # 看不出来：生产者只知道自己手里没有基线，分不清「第一次跑」与「基线没了」。
        # 能看见它的只有比基线活得久的东西，也就是 Prometheus 的时序：计数只增不减，
        # 回落一次就说明基线被重置过。不接这一条，下一次换盘会被静默吞掉（新基线把它当
        # 第一次见），而读数面上一切正常。计数本来是 0 时这条不会响——没有东西可丢。
        - alert: CognevaHostNvmeBaselineLost
          expr: resets(cogneva_host_nvme_replacements_total[1h]) > 0
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe 换盘计数回落：{{ $labels.device }} 的宿主侧基线被重置了"
            description: "`cogneva_host_nvme_replacements_total` 只增不减——同一位次上序列号变了才 +1。它回落只有一个原因：宿主侧状态文件被删、读不懂或换了个用户跑，计数从 0 重来。这不影响磨损与界，但会让下一次换盘被静默吞掉（新基线把它当第一次见）。修法：确认这个位次实际换过几块，把旧计数写回 `COGNEVA_HOST_NVME_STATE` 指向的文件（默认 `~/.local/state/cogneva/nvme-wear.json`）再让下一次抓取覆盖它。"

        # 清单声明几份、live 几份：2026-11-30 现场，`cogneva-evolution` 的 live 副本被
        # 带外改成 0，而清单声明 1——部署器循环就在那个 Pod 里，等于把它自己关了，而
        # 部署面没有任何读数看这个数。读完数是 `scripts/host/cogneva-deployment-replica-drift-reading.sh`
        # （本仓）。
        - alert: CognevaDeploymentReplicaDrift
          expr: cogneva_deployment_replica_drift == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "部署 {{ $labels.deployment }} 的 live 副本数与清单声明不一致"
            description: "`cogneva_deployment_replicas{deployment=\"{{ $labels.deployment }}\"}` 的 manifest 与 live 两个值对不上（live 缺席也算）。这不是一次滚动中的暂时差：`for` 15 分钟给滚动用；过了还在差，就是有人带外改过副本数（`kubectl scale/patch/set`）或清单本身没被应用。确认：`kubectl -n cogneva get deploy {{ $labels.deployment }} -o jsonpath='{.spec.replicas}'` 与树上清单的 `spec.replicas` 对比。"

        # 提前期是导出界那个公式里唯一的政策输入，钉得太短等于「等它响了再买」：
        # 采购与上门要时间，界就是为这段时间留的。低于 30 天时导出的界贴到寿命尽头，
        # 规则响了也已经来不及。这是政策读数自己的守卫，与任何一块盘的现状无关。
        - alert: CognevaHostNvmeLeadTimeTooShort
          expr: cogneva_host_nvme_lead_days < 30
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe 换盘提前期只有 {{ $value }} 天：导出的磨损界会贴到寿命尽头"
            description: "界 = 100 − 提前期 × 日磨损速率，提前期太短就没给采购与上门留出时间。默认 90 天，由 `COGNEVA_HOST_NVME_LEAD_DAYS` 调；调短要同时改换盘流程的时长，否则这一格只是把告警推迟到无可挽回之后。"

        # A6：本机 NVMe 在 5 分钟窗口里 util 超过 50% 的占比。这里只读
        # `node_disk_io_time_seconds_total`：块设备的 `*_time_seconds_total`
        # 在多队列下累加的是请求在飞时间，不是墙钟；`io_time` 是唯一被时钟
        # 界住的写法（仓库的告警契约专门放行这一条，别的拼写会红）。
        # `> bool 0.5` 不能省：过滤比较会把「0」的采样整条丢掉，`avg_over_time`
        # 就只平均剩下的 1，读成「忙的采样里有多大比例忙」，而不是整窗占比。
        - record: "cogneva_host_nvme_util_over_50_fraction_5m"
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

        # A6 的界是规格里的固定比例：任一 5 分钟窗口里超过 50% 的占比不得超过
        # 20%。`for: 5m` 要求连续两个窗口都越界，单次突发不报警；占比高说明
        # 写载荷还在本机（构建缓存、镜像层、备份），先挪走写载荷，不要用这条
        # 判换盘；盘寿命看 `cogneva_host_nvme_wear_headroom_pct` 那一族。
        - alert: CognevaHostNvmeUtilOverBudget
          expr: max by (node, device) (cogneva_host_nvme_util_over_50_fraction_5m) > 0.2
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "NVMe {{ $labels.device }} 的 5 分钟 util>50% 占比是 {{ $value | humanizePercentage }}，超过 20%"
            description: "读数 `cogneva_host_nvme_util_over_50_fraction_5m` 是 `node_disk_io_time_seconds_total` 的 1 分钟 rate 在 5 分钟窗口内超过 0.5 的采样占比；界 20% 来自 specs/multi-site-deployment.md A6。占比高说明写载荷还在本机（构建缓存/镜像层/备份），先挪走写载荷；盘本身的寿命看 `cogneva_host_nvme_wear_headroom_pct` 那一族，不要用这条判换盘。"

    # 文件拆分普查：一个文件里有多个运行实体时，它在文件头回答过「是不是同一条变更轴」
    # 没有。判据是变更轴（人答），探针是运行实体（机器数）；这两条规则只读「问了没有」。
    #
    # 为什么这条判据不在提交门上：它判的是公开树，而读数是宿主侧的一条腿；挂在私有仓
    # 的提交门上时，队友在公开仓里顶出一个多实体文件、没写判词，红会落在下一个提交的人
    # 身上。于是它只作为读数与告警：写文件的人从 CI（`deploy/scripts/tests/
    # file-axis-census.test.sh` 那一族）在推之前就看见，部署侧再兜一道。
    #
    # 两格分开，因为修法相反：
    #   · 问了没答：补一行判词（哪个文件、它是不是同一条轴）；
    #   · 这一拍没量到：校验器不在或跑不动——不是「都答了」。
    - name: cogneva-file-axis-census
      rules:
        - alert: CognevaFileAxisCensusUnanswered
          expr: cogneva_file_axis_census_unanswered > 0
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 个多运行实体的文件没有回答「是不是同一条变更轴」"
            description: "在这个文件的文件头写 `// file-axis: one-axis — 触发: …` 或 `// file-axis: multi-axis — 各轴: …；未拆因: <闭集里的一类> — 证人 …`；判据与闭集见 `deploy/scripts/check-file-axis-census.py`。"

        - alert: CognevaFileAxisCensusUnread
          expr: cogneva_file_axis_census_measured == 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "文件拆分普查这一拍没量到（校验器不在或跑不动）"
            description: "读数上的 `unanswered` 这时不生长——「没量到」与「都答了」在那一格同形，所以它单独一格。"

    # 每日六列红绿表里**没有别人读**的那两格判词。
    #
    # 为什么只给两列立规则：那张表的六格里有四格的界本来就在别处有人读——`rss` 只报不判
    # （瞬时 0.81 那条 `container_memory_near_limit` 拥有它），`redis_mem` 的 0.90 与
    # `redis_memory_near_limit` 同值，`oomkill` / `restarts` 由 `pod_oom_killed`、
    # `pod_restarting_fast` 各自持有。在那四格上再加规则就是同一条界两个信使，喊的次数
    # 加倍而处置不变。剩下两格的界只有这张表自己在判，此前没有任何规则读它——它们在
    # Prometheus 里只是一行没人按它做决定的字。
    #
    # 两格都不比瞬时值：表读的是窗口极值（默认 24 小时），所以这两条说的是「这个窗口里
    # 发生过」，不是「此刻正红」。`for` 只是躲开一次抓取抖动，窗口由生产者自己声明，
    # 不在这里另写一个数。
    - name: cogneva-resource-six-column
      rules:
        # 连接数撞上 maxclients 就是新连接被拒：这是这一列界的定义本身，不是挑出来的比例。
        - alert: CognevaResourceSixColumnConnExhausted
          expr: resource_six_column_state{column="conn",state="red"} == 1
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "Redis 的 connected_clients 在最近一个窗口里撞到过 maxclients，新连接会被拒"
            description: "窗口极值不是瞬时值（窗口多长读 `resource_six_column_window_seconds`，由生产者声明，不在这条规则里写死）：要确认是「此刻仍满」还是「某一刻满过」，跑 `bash scripts/host/cogneva-resource-six-column-reading.sh` 看 connected_clients 与 maxclients 两行的时刻。修法是查谁开了没关（连接池上限、租约 loop 的泄漏），不是直接抬 maxclients——抬界只是把同一条泄漏推迟到下一个更大的数。"

        # 占用超过「这个窗口里提供过的最高界」＝某一次准入放过了界，是结构违规而不是水位高。
        - alert: CognevaResourceSixColumnSlotOverAdmitted
          expr: resource_six_column_state{column="slot",state="red"} == 1
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "构建槽的占用峰值超过了同一窗口里提供过的最高界"
            description: "这是准入放过了一个越界的请求，不是「槽很忙」：忙碌的代理是 holder_seconds 那一列，它只报不判。两侧都是窗口极值（窗口多长读 `resource_six_column_window_seconds`）——拿整窗的占用峰值比此刻的界会因为「界忙时降、闲时爬」而假红，所以这一格只在占用确实越过了那一天提供过的最高界时才红。查构建闸的准入判据与它读的界是不是同一份（`RESERVE_FRESH` 不是持有上限）。"

    # 这条链最前面那本账的两个方向。
    #
    # 账本是 `scripts/data/host-readings.tsv`（只此一本，不在本仓）：一行一个生产者，
    # 第四列列出它发的每一条序列，判词后缀 `=verdict`。下面两条读的是这本账自己有没有
    # 漏人——一条管「端点上的序列在不在账上」，一条管「账上标了判词的有没有读者」。
    #
    # 为什么它们必须在规则里而不是只在脚本里：没有读者这件事本身与「这一面压根没写生产者」
    # 在读数面上逐字同形（都是一条决定也不产生）。把「还剩几条判词没人读」做成序列，再让
    # 一条规则读它，这个缺口才有闭合的可能。
    - name: cogneva-host-readings-ledger
      rules:
        # 印了却没在账上登记：有人悄悄加了一条序列，或者账本漏了一行。两条都得有人补，
        # 所以它没有「承认的欠账」一说——补一行是零成本的，不像补一条读者那样要设计。
        - alert: CognevaHostReadingSeriesUndeclared
          expr: host_reading_series_undeclared > 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主端点上有 {{ $value }} 条序列不在账本里"
            description: "这些序列每一拍都在被采集，但 `scripts/data/host-readings.tsv` 那一行没有登记它们——所以没人说得清端点上一共有多少条、新加的有没有人读。跑 `bash scripts/host/cogneva-host-readings.sh`（key=value 模式）会逐条点名 `undeclared producer=… series=…`：把它们补进那个生产者所在行的第四列。别用加一行新生产者的办法绕过——那会让同一批序列有两个名字。"

        # 账上承诺每一拍都印、生产者跑成了却没印的。与上一条分开：上一条是「有人加了没登记的」，
        # 这一条是「登记过的少了一条」。混在一个数里就只能当值看——账上本来就有一批只在坏事件
        # 才印的序列（标 `=error`），它们缺席是设计。判词亮说明生产者的分支漏了、改名了，
        # 或者换了输出模式而账本没跟上：两种都要有人改，且改哪边很清楚（`# vanished producer=…`）。
        - alert: CognevaHostReadingSeriesVanished
          expr: host_reading_series_vanished > 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主端点上有 {{ $value }} 条账本承诺的序列这一拍没印"
            description: "生产者退 0/1（它跑成了、也判出来了），但账本那一行声明它每一拍都会印的序列少了一条。跑 `bash scripts/host/cogneva-host-readings.sh` 逐条点名 `vanished producer=… series=…`：要么生产者的分支/改名把它弄丢了，要么它只在某些模式下印而账本没写这一层——改生产者，或者把那一行改成实情。只在坏事件才印的序列标 `=error`，标了就不进这个数；生产者退 3 的拍也不进（那是「读不到」，有 `host_reading_producer_unreadable` 那一条）。"

        # 涨过承认的欠账才是新闻。写成 `> 0` 会在第一天就常红（今天就有十几条判词没有读者，
        # 它们分属不同面、要逐个设计规则），而常红等于没有：整条告警会被静音掉，包括它本该
        # 报的那一次增长。上限写在账本表头里（`unread_ceiling=N`），只许变小。
        - alert: CognevaVerdictSeriesUnread
          expr: cogneva_verdict_series_unread > cogneva_verdict_series_ceiling
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "宿主端点上标了判词、却没有规则读的序列涨到了 {{ $value }} 条（超过了已承认的欠账）"
            description: "账本里标 `=verdict` 的序列，在 `deploy/` 下任何一个规则文件里都找不到名字。判词没有读者＝这封信没人收：它红的时候什么都不会发生，与「这一面没在判」完全同形。跑 `bash scripts/host/cogneva-verdict-readers-reading.sh` 逐条点名（`unread_member name=… producer=…`），然后要么给那条判词立一条规则（真有人按它动手），要么把它从 `=verdict` 拿掉（它是值，被人看就够了）——两种修法都要顺手把账本表头的 `unread_ceiling` 调回实测值，只许变小。"

    # 账本上标了判词、也确实有决定可做的几格。判词的定义是「它红的时候有人要动手」，
    # 所以这一组每条都要能说出往哪修；说不出修法的格不在这里立规则，而是从账本上把
    # `=verdict` 拿掉（它是值，不是判词）。
    - name: cogneva-host-readings-verdicts
      rules:
        # 面表里某一面声明要读的读数，按它写的名字取不到值。这不是「那一面坏了」——
        # 那一面坏了有它自己的判词；这是**面表与生产者对不上**：名字写错了，或者那面
        # 压根没写生产者。两种修法都要改面表，不是改读数。
        - alert: CognevaReadingWitnessUnresolved
          expr: reading_witness_unresolved > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 面声明要读的读数按名字取不到"
            description: "面表（`scripts/host/cogneva-reading-witness-reading.sh` 读的那份名册）里逐面写了这一面欠哪个读数，而那个读数名在宿主端点上取不到值。逐面点名读 `reading_witness_face_resolved{face=…} == 0`。修的是面表那一行的名字或那一面的生产者，不是读数本身——同一条链上「读数没有」与「面表写错了」是两件事，这一条只管后者。"

        # 自足表每一格点名的名字，在它自己的正本里还解不解析得到。判据是「写下这个名字的
        # 那一刻它存在」（2026-10-17 两起：一格写着早已被覆盖的状态，另一格读着一个 systemd
        # 根本没有的属性），而名字只会在重构、单元改名、规则换名时失效——静态读法看不见，
        # 只有按拍问一次才看得见。这一条就是那个按拍判词的读者。
        #
        # 为什么留半小时：改名通常落在一笔提交里，两侧（声明表与正本）在同一棵树上是同一步
        # 改完的；半小时之内自己就抹平了。留下的只有跨仓的那种——声明表在脑库、规则正本在
        # 公开仓，一侧先落、另一侧还没跟上，那正是要有人动手的时刻。
        #
        # 为什么不写成 `> 0` 而用 `== 1`：判词本身是 0/1（见生产者表头），计数不在这里；
        # 这一拍解析了几个名字看 `cogneva_declared_identifiers_checked`——名单被读窄时
        # 判词也会是 0，而分母不会跟着说谎。
        - alert: CognevaDeclaredIdentifiersMissing
          expr: max(cogneva_declared_identifiers_missing) == 1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "自足表的声明点到了不存在的名字"
            description: "`scripts/host/cogneva-declared-identifiers-reading.sh` 每一拍把自足声明表里能被机器检查的名字（反引号里的 `backup_*`／`COGNEVA_BACKUP_*` 标识符、`systemctl show … -p <属性>` 的属性名）拿去它自己的正本里解析（规则名查告警规则正本与公开仓树，systemd 属性查该单元自己的属性名册）。`checked` 是这一拍解析了几个名字（分母——表读窄时判词也是 0），判词 1 表示至少有一个名字指向空。跑 `bash scripts/host/cogneva-declared-identifiers-reading.sh --key-value` 与门本身（`scripts/gates/check-declared-identifiers.py`）会逐条点名它在哪一行的哪一格。修的是声明里那个名字（改成正本里此刻的名字，或者把已经不存在的那条声明删掉），不是把名字摘成散文来绕过判据。读不到正本、表或 systemd 时生产者退 3、一条序列都不印，宁可空集也不印 `missing=0`。"

        # 每一面的**第一条读数**有没有读者。读数长出来、每拍都在印、却没有任何规则、面板或
        # 代码读它——这样的读数在读数面上与「这一面压根没写生产者」逐字同形：都是一条决定
        # 也不产生。这一环此前没有任何机器可读的答案，2026-10-28 实测 13 面里 2 面无读者
        # （共用评测臂那两条序列），而已判数在 0/198 上停了八天，读数面一个字都没报。
        #
        # 为什么界是 `> 0` 而不是「涨到几以上」：分母只有 13，欠账从 0 变 1 就是一个整面
        # 没人服务；给它留一个容差，就是把最该抓的那一次留成静默。今天实测 0/13，所以它
        # 现在不红，只在「新面带着一条没人读的读数上线」时响——那一天正是要有人的那一天。
        #
        # 为什么不在这一条里判「读数没了」：这条读数登记在账本里，序列整体消失由
        # `CognevaHostReadingSeriesVanished` 管；读不到时不印序列（不是印 0），所以这里
        # 表达式为空集、不响，那是对的——「这一跑没量」不是「没有缺口」。
        - alert: CognevaFaceFirstReadingUnread
          expr: max(face_first_reading_consumers_unread) > 0
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 面的第一条读数没有任何读者"
            description: "面表（`scripts/data/faces.tsv`）第 10 列点名的那条序列，在公开仓 `deploy/`、`crates/`、`scripts/`、`.github/` 与宿主 `scripts/` 里一处都没有被点名——没有规则读它，没有面板画它，没有代码按它取值。逐面点名读 `face_first_reading_consumer{face=…} == 0`，跑 `bash scripts/host/cogneva-face-first-reading-consumers-reading.sh` 会连同它属于哪个生产者一起印出来。修法只有两种：给这条序列立一个会做决定的读者（一条规则、一块面板、或按它取值的代码），或者把这一面的第一读数换成一条真有读者的读数——换哪一种都要改面表那一格。**不许**用「在注释里提一句」「在登记表里写一遍」充数：那两种都不算读者，普查已经把它们排掉了。"

        # 每一面的第一条读数**有没有生产者**。与上面那条是一对相反方向的缺口：那条问
        # 「印出来有人用吗」，这条问「印得出来吗」。两种缺法在读数面上都表现为「这一面
        # hold」，而修法完全相反（一个要加读者，一个要把生产者接回来）。
        #
        # 2026-11-04 实测：`eval-evidence-reading.sh` 随公开仓那一笔搬到公开仓，宿主读数
        # 聚合器只扫本树的名册，于是它从名册上消失了——`eval_judged_cases` /
        # `eval_bench_cases` 从当天 00:49Z 起再没有样本，两个面的首读数印 absent，
        # `CognevaEvalJudgedStalled` 之类以 `host_reading_producer_up{producer="eval_evidence"}`
        # 为在场证明的规则同时变成空集。那一整天里能照出来的只有「这一面 hold」，
        # 没有任何一格说「生产者搬走了」——而上面这条读者判据当时读的是 0（名字有读者）。
        #
        # 判据是「这个名字在两处登记里都找不到」：宿主名册的自声明，或平台侧的度量名册／
        # `readout` 标签值／记录规则。测试文件提到名字**不算**登记（它只说明有人写过一个
        # 断言，不说明谁在发这条序列）——2026-11-04 正是这一点让缺口读成 0。界取 `> 0`
        # 与上面那条同理：分母只有十几个面，欠账从 0 变 1 就是一个整面没有生产者。
        #
        # 这一条不管「序列此刻缺席」：整族读不到由 `CognevaHostReadingSeriesVanished` 按
        # 账本判，那时这里表达式为空集、不响——「这一跑没量」不是「没有缺口」。
        - alert: CognevaFaceFirstReadingUnregistered
          expr: max(face_first_reading_consumers_unregistered) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "读数正确性"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 面的第一条读数在任何登记里都找不到生产者"
            description: "面表（`scripts/data/faces.tsv`）第 10 列点名的那条序列，在宿主读数名册（脚本头里的 `# reading: producer=` 自声明，本树与公开仓两棵都算）与平台侧登记（`metric_names.rs`、发 `readout` 的源文件、`- record:` 记录规则）里一处都没有出现——没有进程声称自己发它。逐面点名读 `face_first_reading_consumer{face=…,cause=\"unregistered\"}`，跑 `bash scripts/host/cogneva-face-first-reading-consumers-reading.sh` 会印出这一面属于哪个生产者（`producer=-` 就是这里判的那一种）。修法：把生产者的自声明放回一座**聚合器会扫**的树，或者确认那条序列确实停了并把面表那一格换掉——两种都不许靠「在测试里抄一遍名字」充数。"

        # 构建闸管的是**发数**与**每发多宽**，但只管得住走 `cogneva-build.sh` 的那些。
        # 会话里直接起的一发不取槽、不受宽度约束，却和闸里的构建抢同一批核；闸的水位只
        # 数得到闸里的，于是「这台机器被谁压着」在任何读数上都没有答案。2026-10-28 实测
        # 就是这么过的：闸自报 2 发在跑，宿主上另有直接起在会话里的 `cargo test`，load1 到
        # 37（24 核）。
        #
        # 为什么判据是两半同时成立：只有「存在闸外的构建」几乎常亮——人工跑一次 cargo 就是，
        # 那不是事故。它成为事件的时刻是宿主**已经开始不够用**（load1 超过核数的一半，界在
        # 生产者里，不在这条规则里写死），而闸外那一发还在跑。那时修法是确定的：把它挪进闸，
        # 或者等它跑完再起别的。
        #
        # 为什么留 30 分钟：短命的一发（几分钟的 `cargo check`）撞上忙碌时段是常态，喊它只是
        # 把常亮换成一个更长的常亮。半小时还在跑的闸外构建，已经和闸里的构建抢了半小时的核，
        # 而它自己不会因此停下来。
        - alert: CognevaBuildOutsideTheGate
          expr: max(build_containment_saturated_uncontained) == 1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "宿主已被压着，而构建闸外还有构建在跑（几发看 `build_containment_builds{containment=\"outside\"}`）"
            description: "宿主上跑那条 containment 读数（脚本名 `cogneva-host-build-containment-reading.sh`，不在本仓，在值守用的另一棵树里，以 cogneva 用户跑）看两件事：`build_containment_builds{containment=\"outside\"}` 是闸外几发，`build_containment_outside_names` 把每一发往上走到底的那条父链点出来——`systemd<tmux: server<agent-cli<bash<timeout<cargo` 这样的链就是「某个会话里直接敲的」。修法二选一：那一发改用同一棵树里的构建闸包装 `cogneva-build.sh cargo …` 起（取槽、按界分宽度），或者等它跑完再起闸里的活。**不要**抬闸的界——闸外的构建根本不看那个界。"

        # 构建在 slice 里，而那个 slice 没有配额。这一条比「没人在 slice 里」更该响：
        # slice 存在、构建在里面、`systemd-cgls` 也指着它，读起来像「有界」，而
        # `cpu.max` 是 max —— 一个自称有界、实际不设界的属性，比不设界更难发现，
        # 因为查的人会停在「它在那儿」这一步。实测过一个真实形状：配额一度设在每个
        # scope 上而不是 slice 上，一发一个上限，两发同时跑就是两份，总量仍然没有，
        # 而当时所有读数都显示「有配额」。
        #
        # 不等：这不是一个会自己恢复的状态，它要么被改回来，要么一直是假的。
        - alert: CognevaBuildSliceUnbounded
          expr: max(build_containment_slice_unbounded) == 1
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "构建在一个没有配额的 cgroup slice 里（自称有界，实际 cpu.max 是 max）"
            description: "宿主上那条 containment 读数（脚本名 `cogneva-host-build-containment-reading.sh`，不在本仓，在值守用的另一棵树里）印 `build_containment_slice_builds`（里头几发）与 `build_containment_quota_percent`（从那个 slice 的 `cpu.max` 读出来的百分比）。修法：给 slice 本身设总量，不是给每发设一份——`systemctl --user set-property --runtime cogneva-build.slice CPUQuota=<核数×75>%`（走构建闸包装 `cogneva-build.sh` 的构建每次自己会设）；或者把 `COGNEVA_BUILD_SLICE` 改回那一发真正有界的 slice。**不要**把这一条静音：静音之后剩下的读数仍然会说「在 slice 里」，而那正是它要防的谎。"

        # 任务面的两个发布者对不上：同一批任务，两条路径报出来的状态不同。判据是它们
        # 应当一致（同一份正本的两个投影），所以不一致本身就是缺陷，不需要等某个阈值。
        - alert: CognevaTasksPublishersDisagree
          expr: tasks_publishers_agree == 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "任务管理"
            severity: warning
          annotations:
            summary: "任务面的发布者对不上"
            description: "同一批任务经两条路径发布（正本与投影），两边报出来的状态不一致。先跑 `bash scripts/host/cogneva-tasks-face-reading.sh`（不带参数）——它逐个发布者印一行，指出是谁跟谁对不上。修的是让两边读同一份正本，不是把差异抹平。"

        # 「被拒形状 → 它守哪条原则」是**手写的两份表**：宿主提交门的 `PRINCIPLE_CHECKS`
        # （bash）与平台变更账的 `SHAPE_PRINCIPLES`（rust）。一边改名、一边指向另一条原则时，
        # 两份表各自看都完整——宿主按这条拦下提交，平台的账把这次拒绝记在另一条原则上，
        # 而没有一条读数是不同意的。判词由宿主读数每拍比出来（`differs`，同一形状归不同
        # 原则记在 `mismatched`，只有一侧有的记在 `host_only`／`platform_only`，三种修法
        # 不同），这里只是给它一个会有人动手的读者。
        #
        # 为什么留半小时：两张表只在有人改的时候变，一次提交落下分歧就一直在，半小时
        # 漏不掉真的不一致；而刚落地的一次改名会在下一拍就把它消掉，不必让提交者当天
        # 收到一条只活了几分钟的红。
        - alert: CognevaShapeParityDiffers
          expr: max(cogneva_shape_parity_differs) == 1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "宿主与平台两张「被拒形状 → 原则」表有分歧"
            description: "同一次拒绝在两边被记到不同的原则上，或者同一形状只有一侧有。跑 `bash scripts/host/cogneva-shape-parity-reading.sh`：`mismatched` 是两边归了不同原则的形状，`host_only`／`platform_only` 是只有一侧有的形状，`shapes` 是这一拍比了几个形状（分母——两份表都读窄时判词也是 0）。修的是把两份表改成一致：哪一份写错了就改哪一份，不要为了让读数变绿去删形状。"

        # 拒绝在挡，但没有任何免费重投：规则拦下了动作，却没有把它交回请求方。这是
        # 这一族里最贵的断点——拒绝本身是对的行为，缺的是拒绝之后那一步。
        - alert: CognevaRefusalRedispatchBroken
          expr: cogneva_refusal_redispatch_state{state=~"refused_no_redispatch|below_bar|turn_off"} == 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "任务管理"
            severity: warning
          annotations:
            summary: "拒绝之后的交回断了（{{ $labels.state }}）"
            description: "`refused_no_redispatch`：有拒绝、免费重投为 0——规则在挡，被挡的请求没有交回，等于白挡一次；`below_bar`：有完成但不到 1/3，重投通道在跑却交不回大多数；`turn_off`：免费重投 ≥ 10 条任务而完成 0 条，按预登记判据该关掉这条路。三种修法不同，都在 `scripts/host/cogneva-refusal-redispatch-reading.sh` 表头那一格里写着，先看它再动手。"

        # 声明了落地的原则载体，账上没有对应的落地行。判据是「载体在树上说了它已落，
        # 账上能查到那一行」，两者不符就是有一边在说谎；条数不多，每条都能指出是哪一份。
        - alert: CognevaPrincipleSlugNoLanding
          expr: principle_carriers_slug_no_landing > 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "原则管理"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条原则载体声明已落，账上查不到落地行"
            description: "原则载体（`memory/` 里带 `# principle:` 行的那一份）声明了这个 slug 已落地，而账本里没有它落地的行。两种修法：载体说错了就改载体，账漏了就把落地行补上——不要为了消红去改账上的状态。逐条点名跑 `bash scripts/host/cogneva-principle-census-reading.sh`。"

        # 树内写法普查判红了。那几扇门（`$VAR:-` 少了花括号、按 `..` 数层数取根、拿 `$?`
        # 当另一条命令的退出码）今天**没有任何提交进程在跑它们**，所以它们是按拍读的；判词
        # 没有读者的时候，红与绿在读数面上同形，这一条就是那个读者。
        #
        # 为什么留半小时：这几扇门扫的是整棵树，两个会话同时改树时，半个提交的中间态可能
        # 让人误判；而它们守的形状一旦混进树里就会长期留着，半小时的保持漏不掉任何一条真红。
        #
        # 为什么不写成 `> 0`：判词是 0/1，`> 0` 与 `== 1` 在这里同义，写 `== 1` 是为了让读
        # 的人一眼看出它按的是判词而不是计数——计数是旁边的
        # `principle_style_gate_failures`，它是值，红了哪几扇在生产者 stderr 里。
        - alert: CognevaPrincipleStyleGateRed
          expr: max(principle_style_verdict) == 1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "原则管理"
            severity: warning
          annotations:
            summary: "树内写法普查至少有一扇门在拒这棵树（已持续半小时）"
            description: "`scripts/host/cogneva-principle-style-reading.sh` 每一拍跑一圈全树写法门，`principle_style_gate_failures` 是其中红了几扇、`principle_style_gates_judged` 是这一拍真跑了几扇。门名不进序列，只在生产者的 stderr（`failed:<名字,…>`）——手动跑一次 `bash scripts/host/cogneva-principle-style-reading.sh` 就会逐扇印出来。修的是树里的写法，不是这条规则：**不要**把这扇门从名单里拿掉来消红，它被挂上按拍读，正是因为它此前没人跑。"

        # 脑库进料口的退场理由名单与公开仓平台契约的 `as_str` 字面量不同步。这扇门跨两个仓，
        # 提交路径上不保证有公开仓的检出，所以它进不了提交门那一档，只能按拍读——而按拍读
        # 的判词如果没人读，就等于没在判。
        #
        # 为什么要半个小时的保持：两侧是两份各自的提交历史，任何一侧刚落地新值的那几分钟里
        # 另一侧还没跟上，「先落地、后跟进」是正常节奏。2026-10-22 那次事故的形态不是这几分钟，
        # 而是平台加了值之后进料口仍按旧名单拒了整整一天——半小时的保持放得过前者、放不过后者。
        - alert: CognevaRetireReasonsContractDrift
          expr: max(retire_reasons_contract_drift) == 1
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "退场理由名单两侧不同步（脑库进料口 vs 平台契约）"
            description: "`scripts/host/cogneva-retire-reasons-match-reading.sh` 每一拍比一遍两侧的值，`retire_reasons_contract_values` 是这一拍比了几个值（分母）。方向与缺的/多的值都在生产者输出里：跑 `bash scripts/host/cogneva-retire-reasons-match-reading.sh` 会按方向点名。修法是让两侧重新对齐——正本（平台契约 `as_str`）加值时副本同一步跟上是纪律，不是可选项：2026-10-22 平台先加了 `answered_elsewhere`，进料口仍按旧的四个值拒，直到排第 121 条退场才被发现。"

    # 评测臂：`eval_judged_cases` 与 `eval_bench_cases` 一直是两条**没有消费者**的读数
    # ——每拍都在发、面表拿它当首读数，而没有任何规则、面板或代码读它们（2026-10-28
    # 逐面量过：13 个面里没读者的就是这两个）。后果不是抽象的：`judged=0/198` 从 2026-10-19
    # 起停了八天，读数面一切正常，没有任何人被告知。这两条规则就是那两条读数的消费者。
    #
    # 分两条而不是一条，因为修法完全不同：一条问「池子开着、题还剩着，为什么一行都不涨」
    # （泵坏了），另一条问「判出来的用例有多少归不到任何一个基准上」（尺子坏了——归不上的
    # 那些行不是某个基准的 0 分，是这一面看不见的行）。
    - name: cogneva-eval-arm
      rules:
        # 池子开着、还差着题、24 小时内已判数一个都没涨。三个条件缺一不可：
        #   * 池子关着时「不涨」是已知原因，报它等于把已知状况当新故障（2026-10-22 起到
        #     11-04 实测：池 `available=0` 连续八天，`verdict=blocked-on-pool` 自己说出了原因）；
        #   * 题判完了（`remaining=0`）时不涨是对的；
        #   * 24 小时是「一次滚动 + 一轮评测」的量级，短了会把正常的慢轮报成卡死。
        # `changes()` 读的是这一格自己有没有变过，而不是它跟谁比——判据只有一条：涨了没有。
        # 三个叶子各自 `max()` 包一层：告警身份是「规则名 + 返回序列的标签」，不加就会把
        # 报信那条序列的 pod/container 带进身份，同一个状况每滚一次重建就是一条新告警。
        - alert: CognevaEvalJudgedStalled
          expr: |
            max(eval_pool_available) == 1
              and max(eval_judged_remaining) > 0
              and max(changes(eval_judged_cases[24h])) == 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "商用交付"
            severity: warning
          annotations:
            summary: "评测池开着、还差 {{ $value }} 题，24 小时里已判数一题没涨"
            description: "`eval_judged_cases` 是这一面的首读数，24 小时内没有变化，而池子报 `eval_pool_available=1`、还差着题。先看 `eval_last_progress_age_seconds` 与 `eval_runs_by_outcome`：`flat-stalled` 涨说明轮次起得来但中途停住，`flat-fast` 涨说明起不来（网关 503、镜像拉不到），`flat-incomplete` 说明有基准接不上。逐轮看 `eval_verdict` 的成因，再动手。读数：`bash scripts/host/eval-evidence-reading.sh`。"

        # 归不到基准上的用例超过一成。守的是「得分」这一格的诚实边界：`eval_bench_score`
        # 的分母是已判数，归不到基准的那些行两边都不在——它们不会让任何基准变红，只会让
        # 这一面在读数上显得比实际干净。`eval_bench_cases > 0` 是它的在场证明：0 个用例时
        # 这个比值是 0/0，不是「一个都没丢」。
        - alert: CognevaEvalBenchCasesUnattributed
          expr: |
            max(eval_bench_cases) > 0
              and max(eval_bench_unattributed) / max(eval_bench_cases) > 0.1
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可评估"
            severity: warning
          annotations:
            summary: "{{ $value }} 的用例归不到任何一个基准上"
            description: "`eval_bench_unattributed / eval_bench_cases` 超过一成：这些行不进任何基准的得分，也不进任何基准的失败，两个方向都看不见。查：评测轮那一侧的基准名与检查点里的 `scaffold`/`benchmark` 字段是不是同一套写法（改名、大小写、前缀都会让归并落空）。读数：`bash scripts/host/eval-evidence-reading.sh` 的 `bench_unattributed=`。"

        # 还差着题、已判数连续三天一行没涨，不管池子开没开。
        #
        # 与前一条问的不是同一件事。前一条问「池子开着、题还剩着，为什么一行都不涨」，
        # 它**故意**把池子关着的那一段排除在外——那一段的成因已知，报它就是拿已知状况
        # 当新故障。可知不等于有人知道：2026-10-19 到 11-04，判过用例停在 0、池子关了
        # 八天，读数面每一格都正常，没有任何规则、面板或人被告知，这一臂就这样空转了
        # 半个月。这一条补的正是那个空档：不判成因，只判「还差着题，而三天里一行都没
        # 判出来」。成因看 `eval_verdict` 与 `eval_last_run_cause`，前者说能不能成表、
        # 后者说最近一轮的失败是不是全被上游拒了。
        #
        # 为什么界是三天而不是一天：这一臂的等待按小时到天算（配额窗口复位、实例镜像
        # 拉取），一天的界会把一次正常的等待报成故障；三天的界漏不掉半个月。
        # 为什么用 `for: 72h` 而不是一个 72 小时的窗口函数：从未判出过任何一题的臂上
        # `eval_judged_cases` **一直**是 0，`changes(...[72h])` 同样是 0（两种形状都
        # 盖得住），而 `eval_last_progress_age_seconds` 在「从没涨过」时是缺席的
        # （读数印的是 `age_s=-`），拿它当唯一判据会让最坏的那种局面恰好读不到。
        #
        # 代价写在明面上：`for:` 的计时在规则引擎里，Prometheus 重启一次就从头计。这条只
        # 因此会**迟到**，不会早响也不会假绿——本平台的监控栈是装一次、很少重启的那一类，
        # 重启间隔远长于三天。真要连这一层也去掉，就得让读数自己印「已多久没判出一行」
        # 的年龄（把「从没判出过」也算成年龄），那是改生产者，不是改这条规则。
        #
        # `host_reading_producer_up` 是这条规则自己的在场证明：生产者死掉以后，它最后
        # 一次写下的值会一直挂在那儿装活着，那时「没在涨」读的是一份**死掉的读数**，
        # 报出来的是假故障，要修的是读数而不是评测臂。
        - alert: CognevaEvalArmNoRowsInDays
          expr: |
            max(host_reading_producer_up{producer="eval_evidence"}) == 1
              and max(eval_judged_remaining) > 0
              and max(changes(eval_judged_cases[24h])) == 0
          for: 72h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "商用交付"
            severity: warning
          annotations:
            summary: "评测臂还差着题，三天里一行都没判出来"
            description: "`eval_judged_remaining > 0` 而 `eval_judged_cases` 连续三天没有变化，且读数本身是活的（`host_reading_producer_up{producer=\"eval_evidence\"}=1`）。这一条不看池子开没开：池子关着时「不涨」虽是已知原因，但『已知』要有人知道才算数。先看 `eval_verdict`（这一跑成不成表）与 `eval_last_run_cause`（最近一轮的失败是不是全被上游拒了，`upstream-refused` 还带 `eval_last_run_retry_after_seconds`），再看 `eval_runs_by_outcome` 与 `eval_bench_cases`：轮次根本没起、起而不判、判而不归，三种的修法各不相同。读数：`bash scripts/host/eval-evidence-reading.sh`。"

    # 端到端十环：一笔变更从被提出到用户真的用上它。这一族此前一条规则都没有，
    # 而它恰恰是最不能靠肉眼的一族——2026-10-20 与 2026-10-22 两次实测都是「每一环
    # 各自的尺子都合格，整条链却断了」：主线上没有对应镜像（第 3 环），部署器最后
    # 一次落地停在旧 rev（第 4 环），现网工作负载跑的是第三个数（第 6 环）——
    # 滚动 Job 全 Complete、Pod 全就绪、镜像版本各自一致，逐环绿而整链死。
    # 三条分开立，因为三种红的修法不同：有环不 ok 要修那一段链，有环读不到要修那一环
    # 的输入，有环没有判据要补判据；合成一条的话读告警的人只知道「链有问题」。
    - name: cogneva-e2e-rings
      rules:
        # 有判据的环里，有环不是 ok，且不是「构建/部署还在路上」。读的是扣掉第 3、4、6 环
        # 的那一格，不是 `e2e_ten_rings_failed`：第 3、4 环在每次落地后的几分钟内必然红
        # （新版本还没构建出镜像、部署器还没滚到主线），给它们立 `> 0` 会从第一天常红，
        # 而「六小时什么都没落地」这条界已经由 CognevaMainlineImageTooOld 持有。
        # 扣掉之后剩下的红，才是链上真断了一段、不会自己好的那种。
        - alert: CognevaE2eRingFailed
          expr: e2e_ten_rings_failed_settled > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "端到端演练"
            severity: warning
          annotations:
            summary: "端到端链有 {{ $value }} 环不是 ok，且不是还在等构建/部署"
            description: "跑 `bash scripts/host/cogneva-e2e-rings-reading.sh`（不带参数）逐环印一行 `ring_N ok|fail|unread|no_check 原因`，断在第几环就修那一段。第 3、4、6 环在落地途中本来就会红（镜像还没构建、部署器还在滚、滚动到一半），那几环不计入这条告警，也说明它们此刻不是这条的成因。别只看整链的 `e2e_ten_rings_yes`：它只说「不是全通」，说不出断在哪；也别按单环的 `e2e_ten_rings{ring=…}` 判——那一格的 0 把「判了没过」与「读不到」写在同一个值里。"

        # 环的输入这一拍读不到。与上一条分开：上一条是「量到了、不合格」，这一条是
        # 「没量到」，前者去修链，后者去修那一环读的东西（镜像清单、集群、计数器）。
        - alert: CognevaE2eRingUnread
          expr: e2e_ten_rings_unread > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "端到端演练"
            severity: warning
          annotations:
            summary: "端到端链有 {{ $value }} 环这一拍读不到输入"
            description: "这一环有判据，但判据要读的东西（主线 tag、集群状态、计数器文件）这一拍取不到——所以它既不算过也不算不过。`... --prometheus` 里单环值为 -1 才是「没有判据」，读不到在文本报告里印成 `unread`。先看那一环要读的是哪条路径：多数是外部输入没生成（构建还没出 tag），少数是权限或路径写错。"

        # 有环压根没有判据。它不是 0、不是缺席，是这一环本身没被量——十环里少一环
        # 有判据，就等于整链的结论少一段依据，而报告会照常印「其余环 ok」。
        - alert: CognevaE2eRingNoCheck
          expr: e2e_ten_rings_unchecked > 0
          for: 24h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "端到端演练"
            severity: warning
          annotations:
            summary: "端到端链有 {{ $value }} 环没有判据"
            description: "这一环在名册里，但没有任何可执行的判据：它每一拍都被跳过，跳过在报告里长得像 ok。补判据，或者在 `scripts/host/cogneva-e2e-rings-reading.sh` 的环表里写明它为什么不该有判据。给一天的时间窗：新增一环、判据后补是正常节奏，缺判据挂一天才是欠账。"

    # 告警的**回写**：Prometheus 自己求值出来的告警（规则带 `cogneva_io_managed="true"`）每拍被
    # 抄进 `alerts` 表，WebUI 的告警面读的正是这张表。这条链断在哪一段，每种红各自一格——
    # 它们的修法完全不同，合并成一条「镜像坏了」只会让人从第一段开始猜。最后两格不是「抄漏」，
    # 而是「从来不抄」：账本的选择器之外还有正在响的规则，那份账就不是全集。
    - name: cogneva-alert-mirror
      rules:
        # 树上给规则打了标记、集群里的 PrometheusRule 对象一条都没有：清单没 apply。这一档
        # 与下一档的区别是链路断在「清单 → 集群」，不是「配置 → 进程」。
        - alert: CognevaAlertMirrorUnapplied
          expr: max(cogneva_alert_mirror_unapplied) > 0
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "规则库里声明了镜像标记，而集群里的规则对象少了其中几条（见 cogneva_alert_mirror_unapplied_rule）"
            description: "`deploy/observability/manifests/` 里带 `cogneva_io_managed=\"true\"` 的告警，有几条在集群的 `kubectl -n monitoring get prometheusrule` 对象里找不到——按**名字**比，少哪几条由 `cogneva_alert_mirror_unapplied_rule{rule=…}` 点名。修法：重跑观测面的 apply（`scripts/install.sh` 的观测段，或直接 `kubectl apply -f deploy/observability/manifests/`）。给两小时：观测面的 apply 与一次滚动同量级，而收敛循环自己也会在下一拍补上。"

        # 规则上了集群、进程却不知道要抄（活配置里没有 `mirror_alerts`）。这是「落地≠生效」：
        # 清单换了，跑着的那份配置还是旧的，重启一次才对得上。
        - alert: CognevaAlertMirrorUnconfigured
          expr: max(cogneva_alert_mirror_unconfigured) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "规则带镜像标记，但跑着的配置里没有 mirror_alerts"
            description: "集群里已经有带标记的规则，而 ConfigMap `cogneva-json` 里 `observability.infra_watch.mirror_alerts` 缺席：这些标记只是注释，规则响它的、表里什么都没有。修法是让配置生效——滚动一次部署（配置在启动时读），不是改规则。判据是 `cogneva_alert_mirror_configured` 变成 1。给半小时：一次滚动的时间。"

        # 配置对、进程在抄，但这一条没进表。缺口按规则名点名，修法从名单开始查。
        - alert: CognevaAlertMirrorMissing
          expr: max(cogneva_alert_mirror_missing) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条带标记的告警正在 Prometheus 里响，表里却没有开着的行"
            description: "`cogneva_alert_mirror_missing_rule{rule=…}` 点名是哪几条。先看那一拍的进程日志有没有 `alert mirror read failed`（读失败不会 resolve、也不会写新行，只累积自警）；再看规则是不是与进程内 `rules` 重名（重名的会被跳过，那条由进程内求值记账）。给十五分钟：进程每 60 秒一拍，缺口挂十五拍才不是擦肩而过。"

        # 两把尺子量同一件事：写者（镜像）按 `/api/v1/alerts` 判断「还在不在响」，这一面按
        # PromQL `ALERTS{alertstate="firing"}` 判缺口。两个视图不是同一份数据（前者是规则
        # 管理器当前持有的活动告警，后者是求值写下的样本，带 5 分钟陈旧窗），不一致时写者
        # 关掉的行在这一面读起来就是「已恢复」，而 `ALERTS` 里那条继续响——2026-10-26 实测
        # `CognevaAlertAccountNoisy` 就这样在表里 21:48 关掉、在 Prometheus 里烧到 01:51，
        # 而 `CognevaAlertMirrorMissing` 整段没有响。分歧不为 0 时 `missing == 0` 不是证据。
        - alert: CognevaAlertMirrorViewsDisagree
          expr: max(cogneva_alert_mirror_views) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条告警在镜像与读数眼里不在同一个状态上"
            description: "`cogneva_alert_mirror_views_disagree_rule{rule=…,only=…}` 点名是哪几条、只出现在哪一面（`only=\"promql\"`＝读数说有、写者说没有；`only=\"alerts_api\"`＝写者看得见、读数看不见）。修法先查 Prometheus 那两个接口：`/api/v1/alerts` 与 `/api/v1/query?query=ALERTS{alertstate=\"firing\"}` 各自返回什么，再查那一刻有没有规则重载（重载期间规则管理器换组，`/api/v1/alerts` 会短暂少条目）。给十五分钟：5 分钟陈旧窗加上一次重载的时间，正常的关行不该在十五分钟里还看不齐。"

        # 写者那一面读不回来：此时 `views` 印 0，但那个 0 是「没量过」而不是「一致」。
        # 与上一格的 `unmirrored_measured` 同一处置——未知必须自成一态，不能是绿的形状。
        - alert: CognevaAlertMirrorViewsUnreadable
          expr: max(cogneva_alert_mirror_configured) == 1 and max(cogneva_alert_mirror_views_measured) == 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "镜像配置着，但读数读不到写者自己的那个视图"
            description: "读数每拍会额外问一次 `/api/v1/alerts`（写者判断「还在不在响」用的就是它）。这一问失败了：`cogneva_alert_mirror_views_measured=0`，此时 `views` 印 0 但那不是「两个视图一致」，是没比过。另外几格照常有效——读数故意不整体退化成读不到。修法：查宿主能不能经 apiserver service proxy 读到 `/api/v1/alerts`，再查 Prometheus 是否在重启。`configured` 为 0 时这一条不响：没有写者就没有可比的那一面，那一档由 `CognevaAlertMirrorUnconfigured` 说。给十五分钟：进程每 60 秒一拍。"

        # 行还在、`last_seen_at` 不再走动：看的人以为它新鲜，实际没有任何东西在看它。与上一档
        # 的区别是「曾经通过、后来停了」——上一档是「从来没进去」。
        - alert: CognevaAlertMirrorRowsStale
          expr: max(cogneva_alert_mirror_stale_rows) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 行镜像告警开着，但已经有十分钟没人看过它"
            description: "开着的行靠 `last_seen_at` 每拍前进来证明「条件仍然成立」。它停住意味着镜像那一段不再跑（进程活着、只是这一支停了）或者 Prometheus 那边读不回来了。`cogneva_alert_mirror_stale_rule{rule=…}` 点名是哪几条；`cogneva_alert_mirror_oldest_open_age_seconds` 给最老的那一条。先看 `infra_watch_eval_failure` 有没有在同一条原因上响——读失败时镜像故意不 resolve，那时停住是设计，不是故障。"

        # 前四格一直在绿而账本不是全集：Prometheus 里在响、规则不带镜像标记，选择器从来看
        # 不见它们。这一格问的不是「抄漏了」而是「有没有位置抄」。上游规则（kube-prometheus
        # 带的）正是这一档：`KubeJobFailed`、`CPUThrottlingHigh` 都在报真实事件，而平台的
        # 告警面、告警账、`signal_watcher` 开任务的那条链，全都只知道带标记的那 49 条。
        - alert: CognevaAlertMirrorUnmirrored
          expr: max(cogneva_alert_mirror_unmirrored_firing) > 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条告警正在 Prometheus 里响，账本该收下它们，表里却没有行"
            description: "`cogneva_alert_mirror_unmirrored_rule{rule=…}` 点名是哪几条。判据跟着配置走：`mirror_alerts.include_unmarked` 打开时，账本承诺是全集，选择器没盖到的每一条都算在这里；关着时（默认）不带标记的那一批是写下来的决定，落在 `cogneva_alert_mirror_unmirrored_unselected_firing` 里，只印不判。这样分是因为反过来的实测：默认配置下这条判词对着两个已过期的构建失败亮了十几个小时，而它的修法是「要不要放宽选择器」这个设计决定，没人能执行——永远亮的判词与没有判词同价。两种情形都点名，所以「按设计不进账本」与「没有告警」在读数上不同形；升面时读 `unselected` 那一格，不要把它当成绿。"

        # 全集这一面**读不到**：与上一格不同的坏法，修法也不同（一个是设计缺口，一个是探针
        # 自身读不回来）。它必须自成一格，否则读不到会被下一格印成「没有未镜像的告警」。
        - alert: CognevaAlertMirrorUnmirroredUnreadable
          expr: max(cogneva_alert_mirror_unmirrored_measured) == 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "告警镜像读数读不到「全部 firing」那一面，账本完整与否未知"
            description: "读数每拍会额外问一次 `ALERTS{alertstate=\"firing\"}`（不带标记过滤），用来判账本是不是全集。这一问失败了：`cogneva_alert_mirror_unmirrored_measured=0`，此时 `unmirrored_firing` 印 0 但那个 0 是**没读到**、不是**没有**。另外四格照常有效——读数故意不整体退化成读不到，因为丢掉四格有效读数换一个未知更亏。修法：查 Prometheus 能不能回答这条查询（`/api/v1/query?query=ALERTS{alertstate=\"firing\"}`），再查宿主到它的网络代理。给十五分钟：进程每 60 秒一拍。"

    # 表里的告警有没有人看：这一组是这条链的**读者**那一端。前面几组判「该进表的进没进、
    # 进了的还活不活」，都只说明到表为止；表之后原本没有读者，2026-10-22 主线停摆七十分钟，
    # 红与停都进了表、都没人接，而系统里没有任何一个数说「这件事还没人接管」。
    - name: cogneva-alert-attention
      rules:
        # 响了超过窗口（读数自己带 1800 秒）、而**人和机器都没接**。「接了」有两个写者：
        # 人确认（WebUI 告警浮层写 `acknowledged_at`），或 `signal_watcher` 按这条告警的
        # `dedup_key` 开出了任务——后者永远不会写 `acknowledged_at`，所以只看人那一格，
        # 系统恢复自愈之后这条规则会在健康态上永远亮着。
        # 两条修法对应两个断点：人没接 ⇒ 看那条告警并确认；机器没接 ⇒ 查信号接收闸
        # （`cogneva_signal_watcher_held_total` 在涨：LLM 池被暂停时整条自发现都被搁置，
        # 告警也就没人被开成任务）。
        # 这一条自己也会进表、也会被同一个读数数到——那是诚实的：一条「没人看告警」的告警
        # 本身没人看时，它说的仍然是事实，而确认那条原告警之后两者一起 resolve。
        - alert: CognevaAlertUnattended
          expr: max(cogneva_alert_attention_unattended) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有告警响了半小时以上，人和机器都没接（见 cogneva_alert_attention_unattended_rule）"
            description: "`cogneva_alert_attention_unattended_rule{rule=…}` 点名是哪几条，`cogneva_alert_attention_oldest_unattended_age_seconds` 给最老的那一条响了多久。`cogneva_alert_attention_acknowledged` 与 `_filed` 分别数「人确认过」与「机器已开出任务」——两个数是分开的，因为断点不同：前者由 WebUI 告警浮层的确认按钮写（告警重新点火时清空，所以它记的是**这一轮**有没有人接），后者是 `signal_watcher` 按告警的 `dedup_key` 开的那个任务。先看 `_filed` 是不是 0 而 `cogneva_signal_watcher_held_total` 在涨：那是「信号接收闸被 LLM 池暂停」挡住了整条自发现，修法在池，不在告警；否则才逐条处置（能修的修、不能修的确认并写下原因）。两者都做到之后这一条自己会 resolve。"

        # 行还开着，但**没有写者还在看它**：条件早已不成立，只是打开它的那个人再也没回来关。
        # 这是另外两条读数都看不见的坏法——`alert_mirror` 问「该进表的进没进」、
        # `CognevaAlertUnattended` 问「进了有没有人接」，两条都以「这一行说的是真的」为前提，
        # 而孤儿行在它们眼里是一个完全正常的、进行中的告警：计入 firing、计入未接、甚至成为
        # 最老的那一条。唯一的机器可读特征是 `last_seen_at`：写者每次看见条件仍然成立都会推进
        # 它，所以「开着 + 很久没动 = 没人看了」。窗口 900 秒长过任何一次正常滚动（实测部署器
        # 滚动最长 185 秒没有可用 Pod），短到一行孤儿半小时内出现。
        # 修法不是关掉它，是查那个写者：2026-10-23 两行孤儿正是「关行写失败、键照删」留下的，
        # 写者侧修好之后新长出来的孤儿会消失；已经冻住的行得由写者重启后重新 sight 才能关。
        - alert: CognevaAlertUnsighted
          expr: max(cogneva_alert_sighting_unsighted) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有告警行开着，但已经超过十五分钟没有任何写者报告过它的条件仍然成立"
            description: "`cogneva_alert_sighting_unsighted_rule{rule=…}` 点名是哪几条，`cogneva_alert_sighting_oldest_unsighted_age_seconds` 给最老的那一行多久没被报告（负数表示这一行压根没有 `last_seen_at`——从来没被看见过的那一档）。它与 `CognevaAlertUnattended` 是两件事：那一条说「有人看但没人接」，这一条说「连看的人都不在了」，而后者会让前者一直亮着，因为没人接的判断本身依赖这条行还在被写者维持。先查写者：这一组的时间戳由告警写者每拍推进，写者停摆（进程活着、这一支停了）与这一行被孤儿化在读数面上同形，看同一时刻有没有 `infra_watch_eval_failure` 或 Pod 重启；再看这一行的条件是不是早就不成立（Pod 已删、任务已结束），那是它该被关闭却关不掉。给五分钟：最老的那一档已经冻了至少十五分钟，再挂五拍才不是擦肩而过。"

    # 这条链的**第五环**：前面四环（读数、产出者、消费者、判据）各有机器可读的答案，
    # 「这一行归谁」没有。前一组的 `CognevaAlertUnattended` 说的是「有人看但没人接」，
    # 而它自己也答不出该叫谁来接——读的人只能靠记性，读者恰恰是缺的那一环。
    #
    # 判据读两跳，缺一不可：这一行带没带面（规则自己的 `cogneva_io_face`，随行抄进
    # `alerts.labels`），以及那个面在面主表里有没有人。三种无主分开数，因为修法完全不同：
    # 规则没申报面 ⇒ 给规则补标签；面名不在名册 ⇒ 改拼错的名字；面在名册但面主一格是空
    # ⇒ 那是缺位，走缺位那套（具名、限期、派活）。合成一个数会让两边都以为对方在处理。
    #
    # 这一条**今天会亮**，而那是它该说的实话：chart 里那两百多条由进程自己求值的规则还没有
    # 面可申报（配置结构里没有这一格），它们写进表里的行因此全是无主的。补法在另一笔里，
    # 与这条规则无关——判词不因为「还没补完」就该闭嘴，那正是它存在的理由。它不会自己把
    # 自己算进无主（它自己的面有人管），所以补完之后它会真的回绿，而不是永远亮着。
    - name: cogneva-alert-ownership
      rules:
        # 等十五分钟：面标签是规则上的静态性质，一条行的无主不会「自己长好」；十五分钟
        # 只是让一次滚动期间的重建（行关掉又开）不在读数里翻一次面。
        - alert: CognevaAlertFiringUnowned
          expr: max(cogneva_alert_ownership_unowned) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条告警正响着，而没有任何面的读法答得出该谁动"
            description: "`cogneva_alert_ownership_unowned_rule{rule=…,reason=…}` 逐条点名并给出理由：`no_face` 是那条规则没申报面（给规则加 `cogneva_io_face`，值是它判的那个面）；`face_unknown` 是它申报了一个面主表上没有的名字（改标签）；`owner_vacant` 是那个面在名册上但面主一格是空的（这是缺位，得派人，改标签没用）。分母是 `cogneva_alert_ownership_firing`——正 firing 的行数。三种理由分开，是因为把「补标签」和「派人」合成一件事之后，两边都会以为对方在处理。"

    # 这张表本身以什么速度长：前面两组判「进没进表」「进了有没有人看」，都是逐行的读数，
    # 没有一条在看流量。于是「一条规则一小时写几十行」只能靠人去数表才发现——2026-10-22
    # 两笔都是这么发现的：`stream_consumer_stalled` 六小时 82 行（每行一分钟内 resolve，
    # 一个 Pod 一生的抖动），`governance_face_not_on_target` 一拍 17 行（一次注册表读不到
    # 按面报了 17 次）。读表的人先学会「又来了」，真正的停摆就埋在同一张表里。
    - name: cogneva-alert-traffic
      rules:
        # 读数自己带窗口（1 小时）与两个界（12 行、8 条短命行），这里只读它的判词，不另立
        # 阈值：界与被判的对象是同一份字节，才不会出现两处数字各说各话。等十分钟是为了
        # 让「这一小时里出现过一次爆发」与「这一小时一直是这副样子」分开——前者是一次事故，
        # 后者是这条规则该改形状了。
        - alert: CognevaAlertAccountNoisy
          expr: max(cogneva_alert_traffic_noisy) > 0
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "有规则在一小时里往告警账里写了太多行（见 cogneva_alert_traffic_noisy_rule）"
            description: "`cogneva_alert_traffic_noisy_rule{rule=…}` 点名是哪几条，`cogneva_alert_traffic_rows{rule=…}` 给一小时写了几行，`cogneva_alert_traffic_short_lived{rule=…}` 给其中活不过一分钟的有几条，`cogneva_alert_traffic_busiest_episode_rows{rule=…}` 给同一个 dedup_key 上反复写了几行。三种形状三种修法：短命行多 ⇒ 这条判据是「缺席即成立」或每 Pod 一生的那种，给它 `for_seconds`；同一个键反复写 ⇒ 条件在抖，先看被它读的那条读数是不是在两张值之间弹；每个键各一行、键里带 pod 或 replicas ⇒ 按对象报的规则报的是生命周期，不是事故。行数本身不是故障，是这张表还能不能被人读的预算。"

    # A2A 对端面：对端照着错误码和版本协商写自己的重试逻辑，所以这一面「还是不是协议
    # 说的那个样子」得每拍量一次，而且要在对端踩到之前知道。这一族此前没有任何规则读，
    # 读数本身也不在账上——对端面因此是全树唯一一块「改了没有任何人会发现」的地方：
    # 我方的测试跟着我方实现一起改，而对端只会照着旧语义重试，然后在对端那边超时。
    #
    # 只立一条：分母（`a2a_conformance_cells`）与漂移数（`a2a_conformance_drift_cells`）
    # 一起由 `scripts/host/cogneva-a2a-conformance-reading.sh` 每拍送上来，漂移数就是
    # 判词。不另立「读不到」那一条：这一面读不到时一条序列都不印，那是生产者契约里
    # `CognevaHostReadingProducerUnreadable` 管的事，在这里再写一条会是同一个状况两个名字。
    - name: cogneva-a2a-conformance
      rules:
        # 等十五分钟：这一面每拍打十五个请求，2026-10-23 实测网关偶尔一次请求拖到二十秒
        # （同一枚请求连打三次是 0.71 / 1.59 / 0.44 秒，并发打时偶有一格拿到 000 也就是
        # 连不上）。那种抖动是一格的、自己会回来的；能连着十五拍都漂的，才是有人真的改了
        # 对外语义。判据取「持续」而不是「出现过一次」，否则这条规则会教人忽略它。
        - alert: CognevaA2aConformanceDrifted
          expr: a2a_conformance_drift_cells > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "通信"
            severity: warning
          annotations:
            summary: "A2A 对端面有 {{ $value }} 格答得不是协议说的那样"
            description: "对端的重试逻辑建立在这些格子的答复上（错误码、版本协商、名片形状），改了它们等于改了对外契约，而对端不会来问。跑 `bash scripts/host/cogneva-a2a-conformance-reading.sh`（不带 `--prometheus`）逐个印出是哪几格、实得什么、期望什么；`a2a_conformance_cells` 是这一拍比了几格，没有分母的 0 说明不了什么。三种常见来源：网关路由改动带掉了某个方法、版本协商的优先级被调换、名片里的字段按某一版协议改了却漏了另一版。"

    # A2A 发现面：平台外部的对端第一步是拿名片。这一面此前有一份「想要的时候跑一下」
    # 的读数，判据写得再准，在读数面上也与「这一面没人看」同形——网关路由或鉴权层一动，
    # 名片被挪回业务鉴权组这件事就没有任何一个数会变色，而对端连第一步都走不到。
    #
    # 只立一条，读 `a2a_reach_defect`：它是 0/1 判词，1 覆盖三种坏法（名片要凭证、
    # 名片声明 jwt 而 RPC 收匿名调用方、服务不健康、或名片答了别的码）。三种坏法分得开
    # 是在 key=value 档里点名的，不在这里各立一条：序列名一样、只是标签不同的话，
    # 「哪一条在响」会变成读的人自己拼。三条探针的状态码与名片可缓存窗口是值不是判词，
    # 读不读它们不改变这一条。
    #
    # 不另立「读不到」：读不到时这一面一条序列都不印，归 `CognevaHostReadingProducerUnreadable`。
    - name: cogneva-a2a-discovery
      rules:
        # 十五分钟：这一面每拍打三条地址，2026-10-23 实测整趟不到 1 秒。抖动不会是
        # 三次同向的；能连着十五分钟都判「外部对端走不通」的，才是路由或鉴权真的动了。
        - alert: CognevaA2aDiscoveryClosed
          expr: max(a2a_reach_defect) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "通信"
            severity: warning
          annotations:
            summary: "外部对端走不通 A2A 的发现这一步（名片拿不到，或名片说的与业务面做的不一致）"
            description: "跑 `bash scripts/host/cogneva-a2a-discovery-reach-reading.sh`（不带 `--prometheus`）点名是哪一种：`discovery-closed`＝名片要凭证（对端得先有凭证才知道该用什么凭证，闭环，修法是把名片挪回公开组）；`both-open`＝名片声明 jwt 而 RPC 收匿名调用方（声明与实现不符，不是更开放）；`broken-service`＝服务不健康（修服务，不是修路由）；`unexpected`＝名片答了 404/5xx 一类既非 2xx 也非 401/403 的码（路由没挂上或上游坏了）。`a2a_reach_http_status{probe=…}` 是三条探针各拿到的码，`a2a_reach_card_cacheable` 是另一件事（名片有没有给 max-age 窗口），它退化不会点燃这一条。"

    # A2A 对端面·第三方尺子：上面那些 A2A 判据都是「我们照规范写出来的」，写判据的
    # 人与写实现的人是同一拨，判据错在同一个方向上时两边一起错。这一条读的是上游官方
    # 套件（a2aproject/a2a-tck）的名片用例结果——它红的地方没法用「我们的理解就是
    # 这样」解释过去。量的是名片那一层：套件不带凭证，而本平台 RPC 按名片声明的方案要
    # bearer，跑下去只会得到一片 401，那不是「不合规」而是「量法不适用」。
    #
    # 判词取 `a2a_tck_conformant`（1＝全过，0＝名片非 200 或有失败/错误）。`passed`
    # 是分母：没有分母的 0 失败说明不了「比过」，所以读 `failed`/`errors` 的规则应当
    # 连着 `passed > 0` 一起判，而这里判的是同一次跑出来的那个 0/1。
    #
    # 不另立「读不到」：这一面退 3 时一条序列都不印（尺子没装、转发没人答话），
    # 归 `CognevaHostReadingProducerUnreadable{producer="a2a_tck"}`——「套件没跑起来」
    # 与「套件全绿」在读数上必须分开，否则坏掉的是尺子而读数说平台合规。
    - name: cogneva-a2a-tck
      rules:
        # 十五分钟：套件量的是公开名片，名片只在部署或路由改动时才会变；一次滚动
        # 期间的抖动不该点着它，而连着十五分钟不合规就是有东西真的动了对外形状。
        - alert: CognevaA2aTckDrifted
          expr: min(a2a_tck_conformant) < 1
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "通信"
            severity: warning
          annotations:
            summary: "上游 A2A 一致性套件判名片不合规（这套判据不是我们自己写的）"
            description: "跑 `bash scripts/host/cogneva-a2a-tck-reading.sh`（不带 `--prometheus`）看判词与第一条失败用例：`a2a_tck_card_status` 不是 200 说明名片这一条规范要求就没满足（401/403 是名片不公开，404/405 是没这条路由），否则看 `a2a_tck_first` 点名的用例。`a2a_tck_passed` 是同一次跑通过的条数——它掉了又没失败，说明套件本身缩小了覆盖面，而不是平台变好了。套件读的是 `COGNEVA_A2A_TCK_DIR` 指向的那份检出；升级套件等于换尺子，换完要么全绿，要么新红的就是真缺口。"

    # 宿主读数里那三条**判词**此前没有任何规则读它们：生产者每拍都在发，而
    # `CognevaVerdictSeriesUnread` 数的正是这个（2026-10-23 实测 unread=3、ceiling=0）。
    # 一条判词没人读，与「这一面压根没写生产者」在读数面上逐字同形——都是一条决定也不
    # 产生。补读者的方向是给每条判词一条规则，不是把界线调松。
    #
    # 三条的界都照抄生产者自己那一行（`scripts/data/host-readings.tsv` 与脚本开头），
    # 不在这里另立一套数：读数说绿、告警说红的两套界，读的人只会去改自己看得见的那份。
    #
    # `for:` 取的是「多慢才算数」：快车道判的是中位数，一次尖峰不该点着它；产品面占比
    # 是周尺度的量，一小时内的抖动不是「这周没做产品」；记忆预算是事前读数，积起来才
    # 说明这一周的记忆产出压过了产品产出。
    - name: cogneva-host-verdict-readers
      rules:
        - alert: CognevaCommitFastLaneSlow
          expr: max(commit_fast_lane_seconds) > 60
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "提交快车道端到端中位数 {{ $value }} 秒，界是 60 秒"
            description: "跑 `bash scripts/host/cogneva-commit-lane-reading.sh` 看两格：`commit_fast_lane_seconds` 与 `commit_fast_lane_hold_seconds`。只端到端超界、持槽没超，是它在排队（槽数与并发）；两格一起超，是快车道里的门本身慢了。分母看 `commit_fast_lane_samples`——样本个位数时中位数没什么可判的。"

        - alert: CognevaProductCommitShareLow
          expr: min(product_commit_share) < 0.5
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "近 7 天产品面提交占比 {{ $value }}，界是 0.50"
            description: "跑 `bash scripts/host/cogneva-product-commit-share-reading.sh`：分母 `product_commit_total` 是窗口内非 merge 提交数，分子 `product_commit_count` 是其中推进了 `crates/`（`crates/cog-observability/` 以外）的。分子为零而分母不小，说明这一周的提交都在刻度与门禁上；分母也小，说明这一周本来就没提交几笔，先看那一格再谈占比。"

        - alert: CognevaMemoryBudgetOver
          expr: min(brain_budget_remaining) < 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "原则管理"
            severity: warning
          annotations:
            summary: "本周记忆产出超过产品产出 {{ $value }} 篇"
            description: "跑 `bash scripts/host/cogneva-brain-budget-reading.sh` 看三格：`brain_memory_new_7d`、`brain_budget_product_commits`、`brain_budget_product_share`。这条是唯一**事前**判的一格——`UserPromptSubmit` 钩子把缓存卡印在回合开头，余量为负时这一轮不新建记忆文件，要记的教训写进当天流水或写成门测试。判的是「多开文件」，改既有篇不收费。"

        # 「门红了」是回归还是噪声：must-green 里自己会红的成员，每响一次让当时排队的每个
        # 提交者各付一整轮门（15～25 分钟）。判词读的是**同一个**驱动者在窗口里重复出现，
        # 不是「有过一次」——一次是抖动。界与窗口只写在生产者里（`flaky_suite_budget`、
        # `flaky_window_days` 逐拍一起印），这条规则读判词，不另立一套数。
        - alert: CognevaMustGreenFlakeRepeat
          expr: max(must_green_flake_repeat_verdict) > 0
          for: 1h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "原则管理"
            severity: warning
          annotations:
            summary: "同一个 must-green 驱动者在窗口内重复假红"
            description: "跑 `bash scripts/principles/must-green-flake-reading.sh`。先看 `flaky_by_member_window`：它按**成员名**分开数，点到的就是那一份不稳，直接去修那一份。成员名为空时看 `flaky_member_unattributed_window`——那个数说的是「这几条记录说不出是谁」，不是「没有成员在抖」。三种成因都记在这个数里：记录早于 `member=` 那一栏落地（2026-10-28 之前）、`member=` 写的是驱动脚本自己的名字（2026-11-01 之前的整套复检那条路，与 `suite=` 同值，读侧不收）、那次红里点不出子成员。这时才退一步看 `flaky_by_suite_window`（哪个套件堆得高、几次），去那一层里找。界是 `flaky_suite_budget`（默认 3 次／窗口，窗口 7 天），改界改生产者的 `COGNEVA_FLAKE_SUITE_BUDGET`，这条规则读的是判词。下一步是修那一份不稳，不是重试那一笔提交。假红与真红分开数：真红落在 `red/`、不复跑、不进这一堆。别拿负载当解释：`suite-timings.tsv` 里假红与绿的负载分位几乎重合（ok p50 16.3／fail p50 19.9），抖的是某一份本身，不是那个时段的机器。"

        # 面名这一环：正本（另一棵树里的 `scripts/data/faces.tsv`）与树内载体申报的面集合。
        # 这三格此前只有「规则真响之后」才看得见——载体挂着一个正本不认的面，读数面报
        # `face_unknown`，而那要等某条规则真的越界。三条都在没有任何规则响的时候就能红。
        - alert: CognevaFaceNameUnknownToTheTable
          expr: max(face_symmetry_unknown) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "载体申报了 {{ $value }} 个正本不认的面名"
            description: "跑 `bash scripts/host/cogneva-face-symmetry-reading.sh`，看 `unknown_member` 逐行点出的名字：载体里有、`scripts/data/faces.tsv` 里没有。两种成因——改名时正本没跟，或规则里手写了一个正本没有的名字。两条修法不同但都只有一个正确方向：名字以正本为准；确实是新面就先写进正本，再改载体。这个数没有欠账，永远是 0 才对。"

        - alert: CognevaFaceWithoutAnyRule
          expr: max(face_symmetry_uncovered_excess) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "没有告警规则的面超出已承认的欠账 {{ $value }} 个"
            description: "跑 `bash scripts/host/cogneva-face-symmetry-reading.sh`，对比 `uncovered` 与 `ceiling`：`uncovered_member` 是正本里有、`deploy/` 下没有任何规则挂那个名字的面。`ceiling` 抄自 faces.tsv 表头的 `# uncovered_ceiling=N`，只许变小——给一个面写下第一条规则就把它减一。涨过它意味着这一面的告警从「还没人写」变成了「没人在看」。"

        - alert: CognevaFaceTableUnreadable
          expr: max(face_symmetry_invalid) > 0
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "可观测与告警"
            severity: warning
          annotations:
            summary: "面名正本有 {{ $value }} 行读不出来，对账那一拍没有结论"
            description: "跑 `bash scripts/host/cogneva-face-symmetry-reading.sh`，看 `invalid_row` 逐行的原因（列数不够、kind 写成 face/cross 以外、同名声明两次）。正本有坏行时上面两格会停印：残缺的分母会让「少了一个面」和「少了一行」看起来是同一件事，而修法相反。先修表，再看对账结论。"

"#,
    },
    ObservabilityFile {
        path: r#"manifests/16-recordingrules-face-first-readings.yaml"#,
        contents: r#"# 面表里声明的「第一条读数」，如果它本身就是一条能算出来的 PromQL，就用记录规则发布，
# 不走宿主脚本。
#
# 为什么：`scripts/data/faces.tsv` 第 10 列给每一面写一条**按名字取**的读数，面读数的
# 解析方式就是把那个名字当 PromQL 发出去。`资源管理` 欠的是 `buildgate_refused_by_what`，
# 而它此前只活在一个宿主脚本里（`cogneva-buildgate-refused-reading.sh` 印 key=value）——
# 名字对了、形状不对，于是面表上这一格永远是 `absent`，看起来像「这一面没在跑」。
#
# 为什么用记录规则而不是再写一个宿主生产者：要的东西（按 asker×墙 的窗口内增量）在
# Prometheus 里**算得出来**，把同一份数据先从 Prometheus 查出来再用脚本发回去，多一跳、
# 多一个会坏的地方，而且那一跳自己也要求读得通 Prometheus。谁能观测到，谁发布。
#
# 保留的标签就是这张读数的语义：`asker`（谁被拒）× `reason`（哪道墙）。按这两维聚合、
# 把 pod/instance 折掉，是因为「谁被拒」问的是角色不是副本；逐 pod 的明细留在脚本那份
# 更细的读数里（它还印 `dir`、闭集之外的标签值、结构性的零）。
#
# 窗口取 1 小时，与脚本默认窗口一致：同一个名字在两处算的是同一个窗口，两处结论就不会
# 各说一套。要改窗口两处一起改。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-face-first-readings
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-face-first-readings
      rules:
        - record: buildgate_refused_by_what
          expr: sum by (asker, reason) (increase(cogneva_build_gate_refused_total[1h]))
        # 站点余量：容量向量发布的是容量、已分配、需求三组原始读数，而摆放要问的是
        # 「还剩多少」。比值在这里算一次，面与告警读同一个名字，不在两处各算一遍。
        - record: site_cpu_headroom_ratio
          expr: 1 - (sum by (site) (cogneva_site_demand_cpu_millicores) / sum by (site) (cogneva_site_capacity_cpu_millicores))
        - record: site_memory_headroom_ratio
          expr: 1 - (sum by (site) (cogneva_site_demand_memory_bytes) / sum by (site) (cogneva_site_capacity_memory_bytes))
"#,
    },
    ObservabilityFile {
        path: r#"manifests/17-prometheusrule-acceptance-census.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 验收普查（`cogneva_acceptance_items`）自己的四条告警。
#
# 为什么需要：这条读数生产者、读数面、夹具都有，却没有任何规则读它——普查今天变红
# 也不会自己叫人。「四环缺一不算打通」缺的就是这一环。
#
# 四条**分开写**，因为四种坏的修法完全不同：
#   一、有验收项与它自己的判据不符（规格在说谎）→ 改规格或改代码；
#   二、读数整条不见了（生产者崩了、快照读不到）→ 修读数通道；
#   三、读数还在但不再更新（停产的 beat 一直发最后一行）→ 修普查的刷新；
#   四、规格说这一条已经落了，而它的判据跑不出判词（散文／没有命令／路径不存在）
#       → 改那一条的判据，或者把它的状态改回未落。
# 前两条合成一条会栽在同一个形状上：生产者整个停掉时，`stale` 那条表达式返回空集、
# 不响——「缺席」被读成「干净」。这个形状今天已经在别处栽过三次。
#
# 第三条判的是年龄，不是 `time()` 减观测时刻：那条算法只能在真 Prometheus 里验，
# 规则单测里的 `time()` 是真实钟，夹具写不出「已经停了 40 分钟」，测试会在半小时后
# 自己变红。年龄由生产者按自己的钟算好发布，夹具就能钉住。
#
# 四条都带 `cogneva_io_managed`（抄进 `alerts` 表）与 `cogneva_io_face`（响了归哪个面）。
# 面是规则自己的性质，随告警行流进 `alerts.labels`；「面 → 人」那一跳不在这里，由读的人
# 在面主表上 join——面主换人时不该有任何一条规则需要改。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-acceptance-census
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-acceptance-census
      rules:
        # 一、规格与它自己的判据不符。判红只认这一种：pending / error / unjudged /
        # no-command / live-skipped 都不是红——它们是「还没轮到」「跑不起来」「机器判不了」，
        # 把它们算进红，红就不再是「规格在说谎」的意思了。
        #
        # 15 分钟＝三十拍读数。界比读数的拍距长得多，是因为它要抓的是**已经写进树里的
        # 矛盾**，不是一次抖动；而每次判词变动都带着 `taken_at` 与两棵树的 rev，追问谁改的
        # 有据可查。
        #
        # 但「有一条红」不等于「规格在说谎」：普查读的是工作树此刻盘上的样子，三条会话同写
        # 一棵树，别人正在飞的改动会被读成规格与代码对不上。生产者因此逐条判了成因
        # （`cogneva_acceptance_stale_causes`）：`own_scope_clean` 是这条判据自己读的那片
        # 路径干净，规格与代码确实矛盾；`own_scope_dirty` 是那片路径上有未提交改动，等它
        # 提交完再看；`own_scope_unknown` 是取不出路径，这一趟判不了成因。
        #
        # 所以这条规则在**每一条红都落在脏路径上**时不响——那种红过几分钟会自己消失，响了
        # 也只是叫醒人去看别人的编辑。`unknown` 照响：判不了成因不是清白，它既可能是真矛盾
        # 也可能不是，压下去就把真矛盾一起压掉了。成因那一族整条缺席时也照响——缺席读成
        # 干净是这套系统反复栽过的形状，宁可多响一次，不可永久静音。
        #
        # 这条压制只会让这条规则**少响**、不会多响：新表达式是老表达式与一个附加条件的交,
        # 交出来的集合一定是原来的子集。
        - alert: CognevaAcceptanceSpecStale
          expr: |
            max by (verdict) (cogneva_acceptance_items{verdict="stale"}) > 0
            and on()
            (
              sum(cogneva_acceptance_stale_causes{cause=~"own_scope_clean|own_scope_unknown"}) > 0
              or on()
              absent(cogneva_acceptance_stale_causes)
            )
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "落地≠生效"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条验收项的规格与它自己的判据不符（verdict=stale）"
            description: "不是读数坏了，是规格说了「已落」而判据跑不过。逐条点名跑一把普查：`python3 -I scripts/gates/run-spec-acceptance.py --census --root <那棵树> --cwd <cogneva 树>`，看 verdict=stale 的那几行；修的是规格或它点名的代码，不是这条规则。数值是条数，不是持续时间。每一条红都落在它自己读的那片路径的未提交改动上时不响——成因见 `cogneva_acceptance_stale_causes`，先看那片是谁在改。"

        # 二、整条读数不见了。`absent_over_time` 的作用是「窗口内一条样本都没有」，
        # 它不继承被抓序列的标签，所以身份只剩规则名——这是对的：主体是「这条读数」。
        #
        # 35 分钟＝刷新预算（过期门槛 900 秒）＋一趟普查上限（600 秒）＋余量。窗口比
        # 预算长，才不会把「正在跑一趟慢的」判成不见了；短了这条规则就会在每次刷新时
        # 自己响一下，响到最后没人看。
        - alert: CognevaAcceptanceCensusAbsent
          expr: absent_over_time(cogneva_acceptance_items[35m])
          for: 5m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "落地≠生效"
            severity: warning
          annotations:
            summary: "验收普查的读数整条不见了：这一面此刻没有任何判据在跑"
            description: "生产者崩了、快照读不到、或端点抓不到。先跑 `bash scripts/host/cogneva-acceptance-census-reading.sh --prometheus`：出得来就是抓取侧的问题（看 ScrapeConfig 与 9464），出不来就是生产者（看 `host_reading_producer_unreadable` 与它旁边的日志）。"

        # 三、读数还在但不再更新：快照还在、序列还在、判词还是最后一趟那份，`stale=0`
        # 看上去一直绿。这一类只能按年龄判。
        #
        # 1800 秒＝过期门槛 900 ＋一趟普查上限 600 ＋余量 300。写成「生产者自己的钟算好
        # 的年龄」而不是 `time() - 观测时刻`，理由见文件头。
        #
        # 但那个上限是**以前的**一趟的长度：2026-10-27 实测一趟 3623 秒（历史最长 2593），
        # 于是每一趟合法的普查都会越过 1800 秒，这条规则在 00:08 真的响过一次，而那一刻
        # 普查正跑着。年龄单独一个数分不出「正在跑」与「没跑成」，所以要第二个数：
        # 生产者发 `cogneva_acceptance_refresh_running_seconds`（空闲 0，跑着就是这一趟
        # 已经跑了多少秒），拿它把「正在跑且没跑太久」的那段时间从这条规则里减掉。
        #
        # 两个界都要能响：跑着的那段豁免，跑太久（5400 秒＝90 分钟）就不再豁免——一把
        # 卡死的锁会一直「正在跑」，如果豁免没有上界，它会顺便把这条规则永久关掉。
        # 三者缺席任何一个都退回「照旧响」（`unless` 的左边不受影响）：读数面新加一格时
        # 忘了发，代价必须是多响一次，不是永久静音。
        - alert: CognevaAcceptanceCensusOld
          expr: max (cogneva_acceptance_age_seconds) > 1800
                unless (max (cogneva_acceptance_refresh_running_seconds) > 0
                        and max (cogneva_acceptance_refresh_running_seconds) < 5400)
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "落地≠生效"
            severity: warning
          annotations:
            summary: "验收普查最后一趟在 {{ $value | humanizeDuration }} 以前，读数不再更新"
            description: "刷新没跑成：看 `journalctl --user -u cogneva-host-readings -n 100` 里的 `refresh=` 行——`refresh=failed` 带原因，`refresh=skipped reason=in_progress` 说明两拍在抢同一把锁。此刻看到的判词是上一趟的，不是现在。"

        # 四、规格说这一条已经落了，而它的判据跑不出判词。只收三种成因：判据是散文
        # （unjudged）、判据没给出命令（no-command）、判据点名的脚本不存在（missing-script）。
        # 这三种的修法都在**那一条判据自己身上**，所以合成一问。`missing-binary`（这台机器
        # 没装那件工具，归装置）、`timeout`（判据本身太重，要拆）、`error`（文件模式）不进这一问。
        #
        # 为什么 `stale` 覆盖不了它：`stale` 要判据**跑起来并判红**；判据压根跑不起来时，
        # 这一项既不进 `stale` 也不进 `ok`，会一直躲在 `unjudged` 里——验收表看上去只是
        # 「还有些没收尾」，看不出有条目已经声称落地却没人能验证。前者是「判据说不过」，
        # 这一条是「判据说不出话」。
        #
        # 30 分钟＝两拍普查（刷新预算 900 秒）：把一条 check 从散文改成命令的编辑期间会
        # 短暂落进这一问，界比一次编辑长、比一次巡检短。
        - alert: CognevaAcceptanceLandedUnjudgeable
          expr: max (cogneva_acceptance_landed_unjudgeable) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "落地≠生效"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 条验收项，规格说它已经落了，而它的判据跑不出判词"
            description: "判据自身的问题，不是代码：散文当判据（unjudged）、判据没给出命令（no-command）、或判据点名的脚本不存在（missing-script）。点名不用再跑一遍普查：快照最后一行（`census.jsonl`）的 `unjudgeable` 已经逐条列出 `spec`、`id`、`verdict`、`detail`；超过上限时 `unjudgeable_truncated` 为 true，剩下的按同一格式再读一次快照。修法是把那一条的 check 写成能跑的命令，或者把它的状态改回未落。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/18-podmonitor-postgres.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# PodMonitor — 抓 postgres Pod 里的读数边车。
#
# 数据库是这台机器上唯一独占盘、又能把所有面一起拖慢的组件。在此之前「连接
# 耗尽」「最老事务一直在长」「锁等待堆着」「盘写满」这四件事，全都只表现为
# 「平台到处都慢」，没有一处能指回数据库。这份抓取目标就是那处。
#
# 按 Pod 抓、不经 Service：postgres 的 Service 是 headless 且只有 5432 一个
# 端口，为了抓读数去改它对所有写入方的连接面没有好处——而这份读数本来就是
# Pod 级事实（边车与数据库同生同死）。端口名必须与 StatefulSet 里边车声明
# 的端口名一致；两侧写同一个名字，改一侧而漏另一侧时，这个目标会在每条查询
# 里都不存在，而"不存在"看起来和"数据库没连接"一样。
apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: postgres-exporter
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: postgres
      app.kubernetes.io/component: database
  podMetricsEndpoints:
    - port: pg-metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/18-servicemonitor-ingress.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 入口代理的读数：谁在集群里当入口，就抓谁。
#
# 同一个平台可以装在两种入口形态上——k3s 自带 traefik，标准 k8s 通常是
# ingress-nginx——而「入口 5xx 率」这件事两边问的是同一个问题。所以这里不选一个、
# 不把平台写死，而是**两份选择器都交付**：
#
#   - 选择器匹配不到任何 Service 时，Prometheus Operator 不产生目标，也不产生
#     "target down" —— 什么都没发生。所以在一台只有 traefik 的机器上，ingress-nginx
#     那一份是安静的；反过来也一样。
#   - 反过来，如果只交付一份并把目标写死，另一台机器上就是「抓一个不存在的端口」，
#     而抓不到在面板上与"没有请求"同形：入口 5xx 率会画成一条零线，看着像一切正常。
#
# 这条规则的前提是"选择器匹配不到就安静"：如果哪天写成一个写死的地址（static
# target / 直接写 Service DNS），失败就变成 probe_success=0 那种假红。
#
# 端口名都按各自 chart 的默认值写：traefik 的 `metrics`（k3s 自带的安装里默认
# 不暴露，由 ../traefik-metrics-helmchartconfig.yaml 打开）、ingress-nginx 的
# `metrics`（chart 默认开）。
#
# traefik 这份是 **PodMonitor**，不是 ServiceMonitor：k3s 自带 chart 的
# `svc/traefik` 只暴露 `web`（80）与 `websecure`（443），9100 的 `metrics`
# **只在 Pod 上**（chart 把 `--entryPoints.metrics.address=:9100/tcp` 落在容器
# 端口表里，Service 不转它）。ServiceMonitor 的 `endpoints[].port` 必须对上
# Service 的端口名，对不上时 Prometheus Operator 不产生目标、也不报错——面板上
# 就是一条零线，与「入口没有请求」同形。PodMonitor 按 Pod 端口抓，才抓得到。
apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: cogneva-ingress-traefik
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - kube-system
  selector:
    matchLabels:
      app.kubernetes.io/name: traefik
  podMetricsEndpoints:
    - port: metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
---
# ingress-nginx：标准 k8s 形态的入口。命名空间按 chart 的默认值写；
# 装在别的命名空间时，这份选择器匹配不到就安静地不产生目标，而不是抓错地址。
apiVersion: monitoring.coreos.com/v1
kind: ServiceMonitor
metadata:
  name: cogneva-ingress-nginx
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - ingress-nginx
  selector:
    matchLabels:
      app.kubernetes.io/name: ingress-nginx
  endpoints:
    - port: metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/18-servicemonitor-storage.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 向量库的读数：qdrant 自己暴露 /metrics。
#
# 通用清单里这一项叫 LanceDB exporter，本平台不适用：向量库是 qdrant。为读一个
# 已经存在的端点再装一个进程，等于多养一个会独自坏掉的组件。
#
# 这个读数回答一个决策点：检索延迟变慢会被读成"模型变笨"——在同一个回答里它只
# 表现为答得更差，而没有任何一处指着向量库。
#
# 端口名 `http` 与 chart 里 Service 声明的端口名同一个字面量；改一侧而漏另一侧，
# 抓取目标会指向一个没人提供的端口——抓不到与"没有请求"同形。
apiVersion: monitoring.coreos.com/v1
kind: ServiceMonitor
metadata:
  name: cogneva-qdrant
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - cogneva
  selector:
    matchLabels:
      app.kubernetes.io/name: qdrant
  endpoints:
    - port: http
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/19-blackbox-exporter.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# blackbox exporter — 「从集群里面看，这些地址现在通不通」。
#
# 这是全套观测里唯一回答可达性的组件。别的读数都在说"进程活着、队列在动"，
# 而下面的四种坏法在那些读数里全都读作健康：
#   - 入口代理能连上、但某个 Host 的后端不通（集群内每一块面板都还是绿的）；
#   - 代码托管 API 从这台机器不可达（构建与进化静默地一轮轮失败）；
#   - 证书还剩几天（到期那天所有 https 目标一起断，此前没有任何征兆）；
#   - 探测路径本身坏了（那是"没有人问"与"问了没通"的区别）。
#
# 探测目标不写在 Deployment 里，写在 kube-prometheus-stack 的 values
# （additionalScrapeConfigs）：目标是一项采集配置，不是 exporter 自己的配置，
# 而且探针必须由 Prometheus 发起才有时序。这里只提供 exporter 与模块定义。
#
# 两个 ingress 的目标不写 https://grafana.cogneva.local：那个域名在集群内解析
# 不到（它靠宿主的 hosts 或上游 DNS），而探针在集群里跑。改成直接连入口代理的
# Service，用 Host 头表达"我要那个站"——判据要的是"请求能不能走到后端"，不是
# "DNS 配没配对"。
apiVersion: v1
kind: ConfigMap
metadata:
  name: blackbox-exporter-config
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
    app.kubernetes.io/component: reachability
data:
  config.yml: |
    modules:
      # 外部目标：只问"通不通、证书到哪天"。允许 3xx：github.com 与 gitee.com
      # 都会用重定向把匿名请求带到别处，拒绝 3xx 会把"能访问"读成"不可达"。
      http_2xx:
        prober: http
        timeout: 8s
        http:
          valid_status_codes: [200, 204, 301, 302]
          follow_redirects: false
          preferred_ip_protocol: ip4
      # 入口后面是 Grafana：未登录的 GET / 会 302 到 /login，这不是故障。
      http_ingress_grafana:
        prober: http
        timeout: 5s
        http:
          valid_status_codes: [200, 204, 301, 302]
          follow_redirects: false
          preferred_ip_protocol: ip4
          headers:
            Host: grafana.cogneva.local
      # Prometheus 的根路径同样是重定向。
      http_ingress_prometheus:
        prober: http
        timeout: 5s
        http:
          valid_status_codes: [200, 204, 301, 302]
          follow_redirects: false
          preferred_ip_protocol: ip4
          headers:
            Host: prometheus.cogneva.local
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: blackbox-exporter
  namespace: monitoring
  labels:
    app.kubernetes.io/name: blackbox-exporter
    app.kubernetes.io/component: reachability
    app.kubernetes.io/part-of: cog-observability
spec:
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: blackbox-exporter
      app.kubernetes.io/component: reachability
  template:
    metadata:
      labels:
        app.kubernetes.io/name: blackbox-exporter
        app.kubernetes.io/component: reachability
        app.kubernetes.io/part-of: cog-observability
    spec:
      securityContext:
        runAsNonRoot: true
        runAsUser: 65534
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: blackbox-exporter
          image: prom/blackbox-exporter:v0.25.0
          imagePullPolicy: IfNotPresent
          args:
            - --config.file=/etc/blackbox_exporter/config.yml
            - --web.listen-address=:9115
          ports:
            - name: http
              containerPort: 9115
              protocol: TCP
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          # 探针预算显式给出：kubelet 对 timeoutSeconds 默认 1 秒、failureThreshold 默认 3 次，
          # 省略就等于按空闲节点取值；共址构建把节点 load 拉到 20+ 时，1 秒的默认会把好好的
          # Pod 判死重启。
          readinessProbe:
            httpGet:
              path: /-/healthy
              port: http
            initialDelaySeconds: 3
            periodSeconds: 10
            timeoutSeconds: 10
            failureThreshold: 6
          livenessProbe:
            httpGet:
              path: /-/healthy
              port: http
            initialDelaySeconds: 10
            periodSeconds: 30
            timeoutSeconds: 10
            failureThreshold: 5
          resources:
            requests:
              cpu: 10m
              memory: 32Mi
            limits:
              cpu: 200m
              memory: 128Mi
          volumeMounts:
            - name: config
              mountPath: /etc/blackbox_exporter
              readOnly: true
      volumes:
        - name: config
          configMap:
            name: blackbox-exporter-config
---
apiVersion: v1
kind: Service
metadata:
  name: blackbox-exporter
  namespace: monitoring
  labels:
    app.kubernetes.io/name: blackbox-exporter
    app.kubernetes.io/component: reachability
    app.kubernetes.io/part-of: cog-observability
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: blackbox-exporter
    app.kubernetes.io/component: reachability
  ports:
    - name: http
      port: 9115
      targetPort: http
      protocol: TCP
"#,
    },
    ObservabilityFile {
        path: r#"manifests/20-prometheusrule-process-census.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 进程采集器自己的活体。
#
# 采集器是每节点一个的 DaemonSet（`process-census`），它停了以后**屏上没有任何一格
# 会变红**：拓扑面照旧画出 Pod 与容器，只是每一格里写着「采集器 N 秒前刚报过这台
# 节点，但这一拍没有它」。那句话诚实地说明了这一格为什么空，而它同时也是一个
# 「面板」——按 2026-10-23 那条实测，面板上的字与「有人看」之间没有关系：表里正
# firing 十一行、最老一行开了 5550 分钟，写者还在看，人没看。
#
# 所以这一条要能自己喊出来。两条判据分工：
#
# 1. **这台节点上采集器起没起来**——读 kube-state-metrics 的 DaemonSet 就绪数。
#    这条不依赖平台自己的二进制：KSM 一直在跑，DaemonSet 是否就绪是 apiserver 的账。
# 2. **起来了却没报到**——读网关那一侧的上报计数（`process_report_ingest_total` 的
#    `node` 标签）：采集器每一拍报一批，网关按**它自报的节点名**记一格；一台停了，
#    那一格的增长就停在原地，而其它节点的流量照旧——按节点的 `increase` 是 0，按整族
#    的 `max` 却不是。两者分得开，才谈得上「哪一台停了」。
#
# **第二条只在网关带着这个标签之后才判得动。**清单与镜像同提一个 commit，但落地速度
# 不同：清单由收敛循环立刻 apply，镜像要等 CI 绿了才由部署器滚动。旧形状里根本没有
# `node` 这一维，`absent(node!="")` 于是为真——2026-10-27 实测：`CognevaProcessCensusAbsent`
# 在还跑着旧镜像的 `main-d231f81eef17` 上 pending 十五分钟后 firing，而那次部署的网关
# 一个带节点名的序列都还没发过。假警比没有警更坏——它教人忽略这个族。
#
# 所以这里**不写**「一条带节点名的上报都没有」那条规则：它在旧形状下判不出来，只能
# 假响。等镜像滚上来之后再单独加（那时规则落地晚于二进制，缺序列就真的说明没上报）。
# 第 2 条的 `increase == 0` 相反：没有序列就没有结果，旧形状下**不响**，可以先落地。
#
# 为什么不用「采集器自己把 /metrics 挂出来让 Prometheus 抓」：那要在子命令里再起一个
# HTTP 端点、再配一个 PodMonitor，而这条通道本来就已经有一跳——它每分钟往网关报一次，
# 到达时刻就是它的心跳。多一个端点只是多一个会坏的地方。
#
# 每条规则都带 `cogneva_io_managed` 与 `cogneva_io_face`：前者进告警镜像的投递名单，
# 后者回答「这一行响了该谁动」。门在 `check-alert-rule-faces.sh`。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-process-census
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-process-census
      rules:
        # 采集器的 Pod 没起来，或者起来之后反复重启到不了 Ready。
        #
        # 两边都 `max by (namespace, daemonset)`：KSM 的序列还带它自己 Pod 的名字，
        # 那个名字在一次 KSM 滚动里就变了，不该出现在告警行上，也不该参与配对。
        # `for` 取 10 分钟：DaemonSet 滚动更新时旧 Pod 先删、新 Pod 后起，中间就有一
        # 小段 Ready 数掉下去，把界压到一分钟等于把每次正常滚动报成故障。
        - alert: CognevaProcessCensusDown
          expr: |
            max by (namespace, daemonset) (
              kube_daemonset_status_number_ready{namespace="cogneva",daemonset="cogneva-process-census"}
            )
            <
            max by (namespace, daemonset) (
              kube_daemonset_status_desired_number_scheduled{namespace="cogneva",daemonset="cogneva-process-census"}
            )
          for: 10m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 进程采集器有节点没在跑（Ready {{ $value }}）
            description: >-
              DaemonSet `cogneva-process-census` 的就绪数少于应调度数。拓扑面上这些节点
              的每一个容器都会写着「这一拍没有它」——那句话是「没人量」而不是「里面没有
              进程」。看 Pod 为什么没起来：hostPID 被准入策略拒、宿主 cgroup 挂载路径不
              存在、或者它自己在重启。

        # 这台节点上的采集器在跑，但这一窗一次都没报上来。
        #
        # 窗口取 15 分钟、`for` 再等 5 分钟：一拍是 60 秒，网关滚动时那一格会断
        # 一分钟上下，把界压到两拍以内等于把每一次正常的滚动报成故障。
        - alert: CognevaProcessCensusSilent
          expr: |
            max by (node) (
              increase(cogneva_process_report_ingest_total{outcome="accepted",node!=""}[15m])
            ) == 0
          for: 5m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 节点 {{ $labels.node }} 上的进程采集器已经 15 分钟没有报到
            description: >-
              Pod 在跑，但这台节点名下的上报计数在窗口里没有增长。两种都会落成这一条：
              采集器报不上去（网络策略、网关地址变更、`COGNEVA_NODE_NAME` 空着），或者
              网关那一侧在拒收（`outcome="refused"` 在同一窗口里有增长）。先看采集器
              Pod 日志里有没有连不上的回报，再看网关为什么拒。
"#,
    },
    ObservabilityFile {
        path: r#"manifests/21-prometheusrule-build-cache.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 构建缓存越过它的界之后的告警。
#
# 为什么需要：这条读数的四环里缺的是最后一个——生产者有、序列有、面板上画着
# （原先是手写面板，2026-11-15 起改由注册表投影生成），而没有任何一条规则在读它。界被越过这件事
# 于是只能靠人恰好点开面板才看得见，而面板与「有人看」之间没有关系：这一族上一个
# 被这样放着的读数，在表里正 firing 了很久之后才被人发现。
#
# 两条**分开写**，因为坏法不同、修法也不同：
#
#   一、回收跑过了，被允许删的都删了，缓存仍高于界。这不是「还没轮到下一趟」——
#       它说的是「这条界用这个缓存够不着」：界定得比工作集低，或者保留地板占住了
#       必须释放的那一块。修的是界或地板，不是等下一趟。
#   二、缓存越过界之后一直没有回到界下。回收按拍距做，一趟拿不到槽（有构建正在往
#       这里写）就顺延到下一趟；顺延是正常的，连续很多趟都顺延就不是。修的是槽的
#       占用（谁一直持有它），或者回收根本没在跑。
#
# 把两条合成一条，会出现「界够不着」与「暂时没人收」读成同一行：前者再等一万年也
# 不会自己好，后者下一趟就好，而告警只能给出一个结论。
#
# 第二条的界不写死成秒数：一趟多长随拍距配，拍距是一个由生产者发布的数。把界写成
# 常数，等于把「几趟」这个意思抄进规则里，拍距改一次它就悄悄变了意思。所以它比的是
# 拍距的倍数，`max by` 两侧取同一组标签，是一对一的比较。
#
# 第一条的判据只跟 0 比：它问的是「有没有够不着」，不是「还差多少」——差多少是那几格
# 读数自己答的，规则再抄一遍就是第二个口径。
#
# 两条都带 `cogneva_io_managed`（进告警镜像的投递名单）与 `cogneva_io_face`（响了归哪个
# 面）。面随告警行流进存库行，「面 → 人」那一跳在面主表上 join，换面主不用改规则。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-build-cache
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-build-cache
      rules:
        # A5：每站/每节点一条 build-target 读数。claim-store 已经在本节点走查
        # `/var/lib/cogneva-buildah`（`cogneva_image_store_bytes{store="buildah",node=...}`），
        # 这里只把它按节点求和并换成 A5 要求的标签形状：`dir="buildah:<node>"`、
        # `layer="buildah"`。值就是 claim-store 量到的字节，不是常数、也不是另一次走查；
        # 没有 buildah 库的节点不出序列（缺席≠0）。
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

        # 一、回收跑过、够不着。`for` 取 15 分钟而不是更长：这一态不会自己好，等得
        # 越久只是越久没人动；而它也不会抖——够不着是缓存内容与界的关系，不是一次采样
        # 的涨落。
        - alert: CognevaBuildCacheCapUnmet
          expr: max by (job, dir) (cogneva_build_target_unmet_bytes) > 0
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "{{ $labels.job }} 的构建缓存比它的界高 {{ $value }} 字节，而回收已经把能删的都删了"
            description: "不是「还没轮到下一趟回收」：一趟已经跑过，删除结果仍高于界。看同一组标签的 cap 与其 source——source=derived 说明界是跟着卷算出来的，卷紧了界就会低于缓存的工作集；要么把界定对，要么腾出卷。这条规则不判差多少，差多少读 unmet/over_limit 两格。"

        # 二、越过界之后连着很多趟没回到界下。倍数取「六趟」：一趟正常回收之后缓存就
        # 掉回界下、这个计时从零重新开始，所以连续六趟都还在界上意味着这段时间里没有
        # 任何一趟成功过。`for` 与第一条同为 15 分钟，比一趟拍距长，短了会在每次正常
        # 的「刚越界、等着回收」时假响。
        - alert: CognevaBuildCacheOverCap
          expr: max by (job, dir) (cogneva_build_target_over_cap_seconds) > 6 * max by (job, dir) (cogneva_build_target_scan_interval_seconds)
          for: 15m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "资源管理"
            severity: warning
          annotations:
            summary: "{{ $labels.job }} 的构建缓存已连续六趟读数以上高于它的界（{{ $value }} 秒）"
            description: "数值是「这一轮越界已经持续了多久」，不是缓存大小。看同一组标签的 over_cap_total 按 outcome 拆开：busy 在涨说明构建一直占着槽、回收拿不到机会；ungated 在涨说明没有任何东西能说明「此刻有没有构建在跑」，于是谁都不敢删；两者都不涨而这一格还在涨，说明回收没在跑，看它自己的活体。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/22-prometheusrule-code-debt.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 代码欠账登记表与公开树分家之后的告警。
#
# 为什么需要：`scripts/gates/check-code-debt.py` 判的是**另一棵树**（公开仓），判决本身挂在
# 那边的提交门上。于是「源根里多了一个没登记的模块」这件事，第一个知道的人永远是下一个要在
# 这棵树里提交的人——模块的作者提交的是公开仓，从构造上跑不到那道门。2026-10-26 至 10-28
# 三天里触发三次，每次都要一个不相干的人先替作者做完判断，所有会话的提交才继续。
#
# 门留着：一笔落完的树不该与它的登记表分家，那是不变式。缺的是**发现**这一环：门只在下一个人
# 提交时响，而这条序列每一拍都在响。规则读它，于是不一致在几分钟内自己走到告警面上，而不是
# 让一个路过的人代付。
#
# 界是 0 行：这不是「落后多少算多」的问题。登记表与树不一致的每一行都是一次**没做的决定**
# （该搬去实现 crate，还是该补一行登记），而两种修法都在同一个人手里、同一处文件里——没有
# 「等它自己好」的那一档，所以界就是 0，`for` 只是把一拍抖动与一次真不一致分开。
#
# `for` 取 30 分钟：一条登记行的编辑窗口比它短，而这条序列的拍距由宿主读数通道决定（分钟级）。
# 取更长会让「有人正在补登记」与「没人管」在读数上同形太久。
#
# `cogneva_code_debt_tree_dirty` 不进这条判据，但处置要读它：脏树上的不一致可能只是别人正在
# 写的那一半（半截的模块目录、刚生成还没提交的文件），那种情况下动手的人应该等一等，而不是
# 去改登记表。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-code-debt
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-code-debt
      rules:
        - alert: CognevaCodeDebtRowDisagreesWithTree
          expr: max (cogneva_code_debt_rows) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "有 {{ $value }} 行代码欠账登记与公开树不一致"
            description: "两条修法都在同一处：`crates/cog-core` 源根里有模块／目录不在两张名单上 ⇒ 决定它是契约（补一行登记）还是能力（搬去实现 crate）；名单里有而树里已经没有 ⇒ 删那一行（已偿还）。点名不需再跑命令：同一组标签的 `cogneva_code_debt_row{kind,subject}` 已经逐行列出。先看 `cogneva_code_debt_tree_dirty`：为 1 说明那棵树此刻有人正在写，等它提交完再看，别去改登记表。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/24-prometheusrule-debt-edge.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 依赖边钩子自己失效时，谁来说话。
#
# 为什么需要：`30-dependency-edges.sh` 判的是「这一笔要落的索引里，有没有一条没登记的 crate
# 依赖边」。它与同目录另外两份同一个立场：**判不了不拦**——没有 python3、抽不出索引、门自己
# 退 3、`cargo metadata` 跑不动，都只印一行就把提交放过去。那个立场是对的（一条坏掉的钩子
# 不该让所有人提交不了），代价是：钩子失效的时候，每一次提交仍然绿，而唯一的痕迹是账上多出
# 一行 `unmeasured`。
#
# 门留着、读数也留着，缺的是**有人不看着它的时候它自己会响**。宿主读数
# `cogneva-debt-edge-reading.sh` 每拍都在算这个数，而读数要有人去看才叫读数——这不成立：
# 这条判据存在的全部理由，就是「红要落在看得见的地方」。
#
# 为什么 `unmeasured` 用窗口、不是 `> 0`：这本账只追加、不轮转，计数降不回去。写成
# `> 0` 的话，一次瞬时失败（比如某一次 `cargo metadata` 超时）会让这条告警从此常亮，
# 而常亮的告警一天之内就会被人关掉——那时真的失效来了也没人看得见。`increase(...[6h])`
# 是同一个事实加一个地平线：响起来，六小时后自己安静，期间再失败就继续响。
# 序列本身**零也印**（`kind="unmeasured"` 一直在，值常是 0），所以第一次失败就有前一个
# 样本可比，不会像「只在非零时出现」的计数器那样漏掉第一次。
#
# 为什么 `malformed` 是 `> 0`、不给地平线：认不得的行会一直留在文件里，不会自己消失。
# 它是一个**持续状态**（账的形状漂了，或者读者不认新写的词），加上地平线等于到点就不再
# 提它，而这正是这件事唯一不该发生的方向。它清掉的方式只有两种：把文件里那几行清走，
# 或者教读者认那个形状——两种都要人动手。
#
# 两条都不读「挡了几笔」（`kind="unregistered_edge"`／`kind="repaid_edge"`）：被挡的那一笔
# 的提交者当场就看见拒词、当场就能改，那不是需要另外叫人的事。把正常的两态也做成告警，
# 会让这条通道在几天内变成没有人看的东西。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-debt-edge
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-debt-edge
      rules:
        - alert: CognevaDependencyEdgeHookCannotJudge
          expr: sum (increase(cogneva_debt_edge_verdicts{kind="unmeasured"}[6h])) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "依赖边钩子近 6 小时有 {{ $value }} 次判不了、把提交放过去了"
            description: "这盏灯已经灭着：加边的那一笔不会再被点名，而下一道读它的门（不在本仓，脚本名 `check-code-debt`）只会在别人的提交上亮。原因是逐条印在 `cogneva_debt_edge_unmeasured_by_reason{reason}` 上——最常见的是没有 python3、抽不出索引、门自己退 3、`cargo metadata` 跑不动。修好之后账上那一行不会消失（这本账只追加），告警会随窗口自己安静；要立刻清掉就修原因，不要清账。"

        - alert: CognevaDependencyEdgeLedgerUnparsable
          expr: max (cogneva_debt_edge_malformed) > 0
          for: 30m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "变更管理"
            severity: warning
          annotations:
            summary: "依赖边账上有 {{ $value }} 行读不出来"
            description: "写者按 `epoch\\t结局\\t主体\\t细节` 四列追加，读者只认这四列与门自己的词表（`judged`／`unregistered_edge`／`repaid_edge`／`unmeasured`）。读不出来的行不会被丢掉，所以这个数只增不减：账的形状漂了，或者有人加了新词而读者还没认。坏在哪印在 `debt_edge_malformed_top` 上（`bash scripts/host/cogneva-debt-edge-reading.sh` 的 kv 出口）。这一条没有地平线：它不是事件，是持续状态。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/25-prometheusrule-project-control.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 覆盖率量不出来时的判据。
#
# 为什么需要：`cogneva_project_control_unmeasured_total` 早在 `/metrics` 上，但它此前
# 一条规则也没有——读数存在、消费者不存在，于是「这一轮量不了」与「一切正常」在告警面上
# 同形。面板不是消费者：没有人会因为一块面板变色去修东西。
#
# 两格原因各一条规则：`no_baseline` 是计划基线表整张读不出来，这一轮五格覆盖率里有三
# 格的分母都算不了，修的是 `task_plan` 那条读路；`no_tasks` 是任务图读不出来，五格的
# 分母全部落在这一读上，修的是图那条读路。两条不压成一条：修法不同，而把两件事收进
# 一个名字之后，读数面上的 `reading` 标签就白留了。这条回路原来的另外两格
# （`no_ledger`、`cost_unreadable`）随成本指数一起去掉了——token 账读不到只影响成本
# 绩效，而成本绩效不再有任何读者。
#
# 界取 6 小时窗的 `increase`，不是「计数器非零」：这条回路的间隔是 600 秒，一次失败在
# 6 小时窗里留一条，窗口滚过去自己灭掉；一直失败就一直亮——那正是要的。反过来按
# 「非零」判，进程启动以来第一次失败会让规则**永久**点亮（计数器只增不减），那条红
# 再没人能熄。
#
# 不用伴生钟：这是进程自己的计数器，进程停下时序列消失、`increase()` 变空，规则自己
# 静下来；那种情形该响的是进程本身（`background_loop_stalled`），不是这条后果。
#
# **覆盖那几格这里故意没有判据**，理由写在同一份读数的定义处（`project_control.rs` 里
# `COVERABLE_ROWS` 那一段）。一句话：已经开工却没有基线的行，在现网是**冷启动人口**，
# 不是缺陷——它的修法是给那个种类定一份计划，或等它攒够样本，两件事都不是「把行补齐」
# 就能清的。按电平判它，得到的就是一条永远红、谁也灭不掉的告警，而那正是这份文件开头
# 反对的东西。它的判据要等到估算器把自己每一次「因为没样本而跳过」按种类记成计数器，
# 落在那一侧，不在这一侧。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-project-control
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-project-control
      rules:
        - alert: CognevaProjectCoverageUnmeasurable
          expr: |
            sum(increase(cogneva_project_control_unmeasured_total{reading="no_baseline"}[6h])) > 0
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "任务管理"
            severity: warning
          annotations:
            summary: "覆盖率这一轮没能量：6 小时里有 {{ $value }} 轮计划基线读不出来"
            description: "`cogneva_project_control_unmeasured_total{reading=\"no_baseline\"}` 在动，意思是计划基线表整张读不出来，这一轮五格覆盖率里有三格的分母一个都算不了。它不是「覆盖率是零」——那一轮根本没有读数。修的是 `task_plan` 那条读路。判据是这一格不再增长，不是这条红消失。"
        - alert: CognevaProjectCoverageTaskGraphUnreadable
          expr: |
            sum(increase(cogneva_project_control_unmeasured_total{reading="no_tasks"}[6h])) > 0
          for: 10m
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "任务管理"
            severity: warning
          annotations:
            summary: "覆盖率这一轮没能量：6 小时里有 {{ $value }} 轮任务图读不出来"
            description: "`cogneva_project_control_unmeasured_total{reading=\"no_tasks\"}` 在动，意思是任务图整张读不出来，而五格覆盖率的分母全部来自这一读，所以那一轮一行也没量。它不是「覆盖率是零」——那一轮根本没有读数。修的是任务图那条读路，不是 `task_plan`（那是 `no_baseline` 那条）。判据是这一格不再增长，不是这条红消失。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/26-prometheusrule-dispatch-hold.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 派发器留住的行也要有判据：一条工作包没说自己怎样算完，就此停在队列里。
#
# 为什么需要：派发器现在只开「说了怎样算完」的行（`ready_queue::is_dispatchable_work`）。
# 没说的行被留住——这是安全的那一半，行仍 pending、仍看板上，不会以执行器自己的总结
# 收尾而永远无法被证明做过。但「留住」在读数上与「队列本来就安静」同形：`pending` 那一
# 格照样有数，看板照样画得出卡片，没有任何一格说这些行不会开始。派发器自己的日志每进程
# 每种只打一次，它说的是「有过这种行」，不是「现在还有」。
#
# 判据接在 `cogneva_tasks_readings{readout="held_unstated_rows"}` 上：同一趟图读里数出来的
# 那个和，图读成功才有这一格（读失败时序列消失、这条规则自己安静——那时该响的是抓不到
# 指标这件事本身，不是这条后果）。按 `kind` 分的那些格子是给人下钻用的：修法在写出那一行
# 的生产者身上，或者给那个种类补一趟回填，`kind` 就是那只手的名字。
#
# 取 `max` 而不是 `sum`：这一格读的是同一张任务图，报信的每个 Pod 都是它的一个读者、
# 不是它的一块——求和会把「两个人读了同一张图」报成两倍的积压。顺带把 Pod 维聚合掉，
# 告警身份才不会随报信的那个 Pod 重建而换新（subject 门要求的就是这一条）。
#
# 界取「连续 2 小时非零」，不是「非零」：每个回填 pass 每 5 分钟跑一次、一次 400 行，
# 现网最大的那一批（两千二百多条 `change_ledger`）也要半小时上下就清空。也就是说两小时
# 里非零不断，意味着没有任何一趟回填碰得到这些行——不是排队，是没人来。反过来按「非零」判，
# 部署后那一次性回填的半个多小时会当场点亮它，而那条红没有任何动作可做（回填正在做这件
# 事），读的人只会学会忽略它。
#
# 不用伴生钟：这是图上的一个值，进程读不到图时序列就没了，规则自己静下来。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-dispatch-hold
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-dispatch-hold
      rules:
        - alert: CognevaDispatchHoldingUnclosableWork
          expr: |
            max(cogneva_tasks_readings{readout="held_unstated_rows"}) > 0
          for: 2h
          labels:
            cogneva_io_managed: "true"
            cogneva_io_face: "任务管理"
            severity: warning
          annotations:
            summary: "2 小时里有 {{ $value }} 条可执行的行停在队列里，因为它们没说自己怎样算完"
            description: "`cogneva_tasks_readings{readout=\"held_unstated_rows\"}` 连续两小时非零。这些行不是被别的东西挡着：派发器不开它们，是因为它们没有验收判据，开局就等于一次无法被证明做过的运行。逐 `kind` 看 `cogneva_task_held_unstated_rows` 是哪一类：修法在写出这一类行的生产者（它提交时该带上判据），或者给这一类补一趟回填——回填每 5 分钟一趟、一趟 400 行，两小时还在就说明没有哪一趟碰得到它们。别去逐条补判据：同一类行会继续按原来的样子被写出来，红了又填、填了又红。"
"#,
    },
    ObservabilityFile {
        path: r#"manifests/27-log-collector.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 节点级日志采集：每台节点一个 pod，把 `cogneva` 命名空间里每个容器的标准输出
# 送进 Loki。
#
# 为什么需要它：网关、进化、安全网关与各独立子命令在自己的进程里直推 Loki，这条路
# 只覆盖「本平台的二进制」。同命名空间里还跑着库、缓存、向量库、入口代理、镜像仓库
# 与各种边车——这些第三方容器的日志此前只写节点上的 /var/log/pods，容器一删就没了。
# 「postgres 为什么拒绝连接」「registry 为什么推不上去」正是要读那一段的时候。
#
# 谁不采：已经在进程里直推的容器，采集一次就等于同一行日志进 Loki 两遍。判据是 Pod
# 上的标签 `cogneva.io/logs: self`——**凡该 Pod 的非 init 容器都在自己直推**的 Pod 才
# 带这个标签（init 容器永远不直推：它们跑的是 sh 脚本）。所以丢弃规则两头都限住：
#
#   self;(false)?  —— 标签是 self 且不是 init 容器 ⇒ 丢
#
# 读法：两个源标签用 `;` 连起来再整串匹配。标签在而 `__meta_kubernetes_pod_container_init`
# 缺（非 init 容器）时得到 `self;`，同样落进上面那个正则——失效方向是「多丢」而不是
# 「重复写」，因为重复写会一直涨、而少采的那一行下一次部署就能补。
#
# 为什么是 Alloy 而不是 promtail：promtail 自 2025-03 起停止维护，3.4.1 在本集群
# （k8s 1.36）上 pod 发现静默返回零目标——进程活着、/ready 报「没有日志可跟」、一行
# 也不采，而日志面上它与「没有容器在说话」同形。Alloy 是它的官方继任者，relabel
# 语义逐条相同，所以上面那条两源标签的规则可以原样搬过来。
#
# 也不能换成按 Pod 标签过滤的那类采集器（Vector 一类）：它们只认 Pod 标签选择器，
# 标签为 self 的 Pod 是整台丢掉，**init 容器跟着一起丢**——而那正是「Pod 为什么卡在
# Init」唯一的第一现场。init 与非 init 两分只有 relabel 的
# `__meta_kubernetes_pod_container_init` 能给。
#
# 有一处刻意不贴标签：cogneva-registry。同一个 Pod 里 registry 容器是第三方镜像、
# 不直推，贴了标签就等于把镜像仓库自己的日志一起丢掉——而它是「镜像推不上去」这类
# 故障唯一的第一现场。代价是同 Pod 的 volume-walker 边车（它会直推）多进一份原始
# 行。这条边车每轮只说几句话，重复量按行算得出来；换掉它是让 registry 变哑。
# 门禁 `crates/cogneva/tests/a_pod_that_ships_its_own_logs_is_the_one_the_collector_skips_test.rs`
# 把这条界线钉在树上：贴了标签的 Pod 里每个非 init 容器都必须自己直推。
---
apiVersion: v1
kind: ServiceAccount
metadata:
  name: log-collector
  namespace: monitoring
  labels:
    app.kubernetes.io/name: log-collector
    app.kubernetes.io/part-of: cog-observability
---
# 只读 Pod/Namespace 列表：发现「这一刻有哪些 Pod、在哪个节点、叫什么名字」，以及
# Pod 所在命名空间的元数据。日志文件由 hostPath 直接读，不经过 apiserver，所以不需要
# logs 子资源。
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: log-collector
  labels:
    app.kubernetes.io/name: log-collector
    app.kubernetes.io/part-of: cog-observability
rules:
  - apiGroups: [""]
    resources: ["pods", "namespaces"]
    verbs: ["get", "list", "watch"]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata:
  name: log-collector
  labels:
    app.kubernetes.io/name: log-collector
    app.kubernetes.io/part-of: cog-observability
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: ClusterRole
  name: log-collector
subjects:
  - kind: ServiceAccount
    name: log-collector
    namespace: monitoring
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: log-collector-config
  namespace: monitoring
  labels:
    app.kubernetes.io/name: log-collector
    app.kubernetes.io/part-of: cog-observability
data:
  config.alloy: |
    // 发现本节点上的 Pod，并把元数据摊成 Loki 的流标签。
    discovery.kubernetes "pods" {
      role = "pod"

      namespaces {
        names = ["cogneva"]
      }
    }

    discovery.relabel "pods" {
      targets = discovery.kubernetes.pods.targets

      rule {
        source_labels = ["__meta_kubernetes_namespace"]
        target_label  = "namespace"
      }
      rule {
        source_labels = ["__meta_kubernetes_pod_name"]
        target_label  = "pod"
      }
      rule {
        source_labels = ["__meta_kubernetes_pod_container_name"]
        target_label  = "container"
      }
      rule {
        source_labels = ["__meta_kubernetes_pod_node_name"]
        target_label  = "node"
      }

      // 服务名与进程内直推用的是同一把尺子（`app.kubernetes.io/component`），
      // 两边的流在查询时按同一个 service 过滤得到。没有那个标签的 Pod 退化成
      // 容器名——空着一个 service 会让「按服务查」漏掉整台 Pod。
      rule {
        source_labels = ["__meta_kubernetes_pod_label_app_kubernetes_io_component"]
        target_label  = "service"
      }
      rule {
        source_labels = ["__meta_kubernetes_pod_label_app_kubernetes_io_component", "__meta_kubernetes_pod_container_name"]
        separator     = ";"
        regex         = "^;(.*)$"
        target_label  = "service"
        replacement   = "$1"
      }

      rule {
        source_labels = ["__meta_kubernetes_pod_uid", "__meta_kubernetes_pod_container_name"]
        separator     = "/"
        target_label  = "__path__"
        replacement   = "/var/log/pods/*$1/*.log"
      }

      // 已经在进程里直推的容器（见文件头）。init 容器不在此列：它们跑的是
      // 种子、迁移、GC 这类脚本，日志只有标准输出这一条路。
      rule {
        source_labels = ["__meta_kubernetes_pod_label_cogneva_io_logs", "__meta_kubernetes_pod_container_init"]
        separator     = ";"
        regex         = "self;(false)?"
        action        = "drop"
      }
    }

    // `loki.source.file` 只认精确文件路径；上面的 `__path__` 里那几个 `*`
    // （节点上目录名是 `<命名空间>_<Pod>_<uid>`，文件名是第几次重启）由这一层
    // 摊开。少了它，采集器会拿带 `*` 的字符串去 stat，每一行都报 no such file，
    // 而进程本身是绿的。
    local.file_match "pods" {
      path_targets = discovery.relabel.pods.output
      sync_period  = "10s"
    }

    // containerd 写的是 CRI 格式（`<时间> <流> <P|F> <正文>`）；loki.source.file
    // 默认按 CRI 解析（`cri = true`），时间戳与流标记拆出来，正文才是正文。
    loki.source.file "pods" {
      targets    = local.file_match.pods.targets
      forward_to = [loki.write.default.receiver]
    }

    loki.write "default" {
      endpoint {
        url        = "http://loki.monitoring.svc.cluster.local:3100/loki/api/v1/push"
        batch_wait = "1s"
        batch_size = "1MiB"
      }
    }
---
apiVersion: apps/v1
kind: DaemonSet
metadata:
  name: log-collector
  namespace: monitoring
  labels:
    app.kubernetes.io/name: log-collector
    app.kubernetes.io/part-of: cog-observability
spec:
  selector:
    matchLabels:
      app.kubernetes.io/name: log-collector
  updateStrategy:
    type: RollingUpdate
    rollingUpdate:
      maxUnavailable: 1
  template:
    metadata:
      labels:
        app.kubernetes.io/name: log-collector
        app.kubernetes.io/part-of: cog-observability
    spec:
      serviceAccountName: log-collector
      # 控制面节点上也要有：它的 Pod 日志与别处一样会消失。
      tolerations:
        - operator: Exists
      containers:
        - name: alloy
          image: grafana/alloy:v1.9.2
          args:
            - run
            - /etc/alloy/config.alloy
            - --storage.path=/var/lib/alloy/data
            - --server.http.listen-addr=0.0.0.0:12345
          ports:
            - name: http-metrics
              containerPort: 12345
          # 就绪与存活都读 Alloy 自己的健康端点。`/-/ready` 答 200 当且仅当配置
          # 解析成功、各组件已经起来；只探端口的话，一份语法坏的配置会让进程活着、
          # 一行都不采。
          #
          # 探针预算显式给出：kubelet 对 timeoutSeconds 默认 1 秒、failureThreshold
          # 默认 3 次，省略就是按空闲节点取值——共址构建把节点 load 拉到 20+ 时，
          # kubelet 连自己的 Pod IP 都 dial 不进去，采集器会被 liveness 杀掉。
          readinessProbe:
            httpGet:
              path: /-/ready
              port: http-metrics
            initialDelaySeconds: 10
            periodSeconds: 10
            timeoutSeconds: 10
            failureThreshold: 3
          livenessProbe:
            httpGet:
              path: /-/healthy
              port: http-metrics
            initialDelaySeconds: 30
            periodSeconds: 20
            timeoutSeconds: 10
            failureThreshold: 3
          resources:
            requests:
              cpu: 20m
              memory: 64Mi
            limits:
              cpu: 400m
              memory: 512Mi
          securityContext:
            # 宿主上的 /var/log/pods 归 root，非 root 读不到；只读挂载把能做的事
            # 限在「读日志文件」。
            runAsUser: 0
            readOnlyRootFilesystem: true
          volumeMounts:
            - name: config
              mountPath: /etc/alloy
              readOnly: true
            - name: pods
              mountPath: /var/log/pods
              readOnly: true
            - name: data
              mountPath: /var/lib/alloy
      volumes:
        - name: config
          configMap:
            name: log-collector-config
        - name: pods
          hostPath:
            path: /var/log/pods
            type: Directory
        # 读到哪了落在这张卷上。放在容器文件系统里的话，一次重启就从文件头重读
        # 一遍，同样的行会再进一次 Loki。
        - name: data
          hostPath:
            path: /var/lib/log-collector
            type: DirectoryOrCreate
"#,
    },
    ObservabilityFile {
        path: r#"manifests/28-prometheusrule-log-collector.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# 节点级日志采集器（Grafana Alloy，`27-log-collector.yaml`）自己的活体。
#
# 它停了以后**没有任何一格会变红**：Loki 照常健康、面板照常出图，只是「第三方容器的
# 日志」这一整类读数从那一刻起不再增长——与「这台机器上没有第三方容器在说话」同形。
# 缺口只在有人真去查一条日志时才会被发现，而那时已经丢了。
#
# 四条判据分工，与进程采集器那一族同一把尺子：
#
# 1. **起来了没有**——读 kube-state-metrics 的 DaemonSet 就绪数与应调度数。这条不依赖
#    平台自己的二进制：DaemonSet 是否就绪是 apiserver 的账。
# 2. **这个 DaemonSet 还在不在**——`absent`。第 1 条在对象整个消失时什么都不返回，
#    于是「一台都没起来」与「一切正常」在告警面上同形。
# 3. **它有东西可跟吗**——读采集器自己报的活跃文件数。前两条都绿、而这一条是零，
#    正是 2026-11-03 实测到的那个失效形态：Pod Running、探针全绿、一行也不采。
#    它不按「送上去多少行」判——安静是正常的，库和缓存完全可能几个钟头不吐一个字；
#    按「有没有目标」判不随流量起伏，`cogneva` 命名空间里只要还有 Pod 就必须非零。
# 4. **收下的都写进去了吗**——往 Loki 写时被拒的行只有采集器自己记着；Loki 那边
#    什么也不会说，查询只会少几行。
#
# 第 2 条挂了 Loki 在场的条件：`BACKENDS=0` 的安装本来就不装日志后端，那里采集器
# 缺席是对的，按缺席报红就是一条永远亮着、只能被关掉的规则。判 Loki 在不在用
# kube-state-metrics 的 `kube_pod_info`（它一直在跑）。第 3 条同理：采集器缺席时它
# 的指标本来就不存在，所以要挂「DaemonSet 已就绪」这个前提。
#
# 第 3、4 条读的是采集器自己导出的指标，抓取目标在同目录的
# `29-podmonitor-log-collector.yaml`——那份没落地，这两条就是两条永远不存在的规则。
#
# 每条规则都带 `cogneva_io_managed` 与 `cogneva_io_face`：前者进告警镜像的投递名单，
# 后者回答「这一行响了该谁动」。门在 `check-alert-rule-faces.sh`。
apiVersion: monitoring.coreos.com/v1
kind: PrometheusRule
metadata:
  name: cogneva-log-collector
  namespace: monitoring
  labels:
    release: kube-prometheus-stack
spec:
  groups:
    - name: cogneva-log-collector
      rules:
        # 有节点没跑起来，或者跑起来之后反复重启到不了 Ready。
        #
        # 两边都 `max by (namespace, daemonset)`：KSM 的序列还带它自己 Pod 的名字，
        # 那个名字在一次 KSM 滚动里就变了，不该出现在告警行上，也不该参与配对。
        # `for` 取 10 分钟：DaemonSet 滚动时旧 Pod 先删、新 Pod 后起，中间有一小段
        # Ready 数掉下去，把界压到一分钟等于把每次正常滚动报成故障。
        - alert: CognevaLogCollectorDown
          expr: |
            max by (namespace, daemonset) (
              kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector"}
            )
            <
            max by (namespace, daemonset) (
              kube_daemonset_status_desired_number_scheduled{namespace="monitoring",daemonset="log-collector"}
            )
          for: 10m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 节点日志采集器有节点没在跑（Ready {{ $value }}）
            description: >-
              DaemonSet `log-collector` 的就绪数少于应调度数。这些节点上第三方容器的标准输出
              从此刻起不再进 Loki，而 Loki 与面板都不会显示任何异常。看 Pod 为什么没起来：
              /var/log/pods 与 /var/lib/log-collector 挂载失败、配置解析不过（探针读的是 /-/ready）、
              或者它在重启。

        # DaemonSet 对象整个不见了。此时第 1 条返回空集、不响，必须由这条来喊。
        #
        # `for` 取 5 分钟：收敛循环重放清单时会短暂重建对象，那个窗口不该报红。
        - alert: CognevaLogCollectorAbsent
          expr: |
            absent(
              max by (namespace, daemonset) (
                kube_daemonset_status_desired_number_scheduled{namespace="monitoring",daemonset="log-collector"}
              )
            )
            and on()
            count(kube_pod_info{namespace="monitoring",pod=~"loki-.*"}) > 0
          for: 5m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 节点日志采集器整个不见了（Loki 还在）
            description: >-
              Loki 在跑，但 `monitoring` 里没有名为 `log-collector` 的 DaemonSet。`cogneva`
              命名空间里第三方容器的日志此刻只写在节点磁盘上，随 Pod 删除一起消失。
              别人手工删过它，或者收敛循环这一族清单没落地。

        # 采集器在跑，却一台容器都没在跟。
        #
        # 这正是 2026-11-03 实测到的失效形态：Pod Running、就绪绿、探针全绿，
        # 而它一个文件都没跟——日志面上与「没人在说话」同形。前两条都看不见它：
        # 对象在、Pod 就绪，读的都是 apiserver 的账。判据必须读采集器自己报的
        # 「当前跟了几个文件」，那是它唯一说得出口的「我看得见东西」。
        #
        # 为什么不是「送上去多少行」：安静是正常的，库和缓存可以几个钟头不吐一个字。
        # 「有没有目标」不随流量起伏：`cogneva` 命名空间里只要还有 Pod，这个数就
        # 必须非零。`for` 取 30 分钟：采集器重启后的第一轮同步、单个文件轮转都在
        # 这个量级以内自己恢复。
        - alert: CognevaLogCollectorBlind
          expr: |
            max(loki_source_file_files_active_total{component_id="loki.source.file.pods"}) == 0
            and on()
            max(kube_daemonset_status_number_ready{namespace="monitoring",daemonset="log-collector"}) > 0
            and on()
            count(kube_pod_info{namespace="cogneva"}) > 0
          for: 30m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 节点日志采集器在跑，但一台容器的日志都没在跟
            description: >-
              采集器报的当前跟踪文件数是 0，而 `cogneva` 命名空间里有 Pod、DaemonSet
              也已就绪。此刻第三方容器的标准输出没有任何去处，且 Loki 与面板都不会显示
              异常。先看它的日志里有没有「failed to tail file」：文件路径拼错（目录名是
              `<命名空间>_<Pod>_<uid>`）与 pod 发现拿不到目标，是这条读数归零的两种常见
              原因。

        # 采集器收下了，往 Loki 写的时候丢掉了。
        #
        # 沉掉的行在 Loki 那边不存在，查询看不见缺了哪一行，只有采集器自己记着。
        # 按 30 分钟增量判而不是按总量：这是只增不减的计数器，按总量判会让第一次
        # 丢包永久点亮。
        - alert: CognevaLogCollectorDroppingEntries
          expr: |
            sum(increase(loki_write_dropped_entries_total{component_id="loki.write.default"}[30m])) > 0
          for: 5m
          labels:
            severity: warning
            cogneva_io_managed: "true"
            cogneva_io_face: 可观测与告警
          annotations:
            summary: 节点日志采集器往 Loki 写的时候在丢行（30 分钟 {{ $value }} 行）
            description: >-
              `reason` 标签说明为什么：`rate_limited` 是 Loki 的摄入限流、
              `line_too_long` 是单行超过上限、`ingester_error` 是后端拒绝。
              这些行只有节点磁盘上一份，过一会儿随 Pod 删除一起消失。
"#,
    },
    ObservabilityFile {
        path: r#"manifests/29-podmonitor-log-collector.yaml"#,
        contents: r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# PodMonitor — 抓节点级日志采集器（`27-log-collector.yaml` 的 Alloy）自己的读数。
#
# 为什么需要这份：采集器的两种失效在别处都看不见。第一种是 2026-11-03 实测到的
# ——Pod Running、探针全绿、一行也不采（promtail 3.4.1 在本集群 pod 发现返回零
# 目标），日志面上它与「这台机器上没有容器在说话」同形；第二种是往 Loki 写的时候
# 被拒（限流、单行超长），行在采集器里被丢掉，Loki 那边什么也不会说。
# 前者靠 `loki_source_file_files_active_total`，后者靠
# `loki_write_dropped_entries_total`，两条都在这个端点上。
#
# 按 Pod 抓、不经 Service：采集器是每节点一个的 DaemonSet，没有稳定的服务面，
# 而这份读数的语义就是「每台节点自己的采集器」，按 Pod 抓正好一台一条。
apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: log-collector
  namespace: monitoring
  labels:
    app.kubernetes.io/part-of: cog-observability
spec:
  namespaceSelector:
    matchNames:
      - monitoring
  selector:
    matchLabels:
      app.kubernetes.io/name: log-collector
  podMetricsEndpoints:
    # 端口名必须与 27 里声明的端口名一致：抓一个没人提供的端口，等于这两条
    # 告警在每条查询里都不存在，而「不存在」看起来和「没发生」一样。
    - port: http-metrics
      path: /metrics
      interval: 30s
      scrapeTimeout: 10s
      honorLabels: true
"#,
    },
    ObservabilityFile {
        path: r#"manifests/delivery-dispositions.txt"#,
        contents: r#"# 这份目录里每个清单的交付处置。两个消费面共用它：安装脚本
# `../scripts/install.sh`（首次安装）与集群内收敛循环（部署器 Pod，周期比对
# 现场与仓库并修回漂移）。两块都不能自己留一份判断——两份判断一定会分叉，
# 而分叉的后果是「装的时候跳过、收敛的时候照做」这种互相拆台。
#
# 目录里有几个 `*.yaml`，这里就得有几行，一行不多一行不少：这张表是**整套
# 清单的盘点**，加一个新文件必须在这里写下它算什么、为什么。门禁按此检查
# （见 crates/cogneva/tests/observability_stack_convergence_test.rs），安装
# 脚本对缺行只警告不拦——记账的小疏漏不该挡住监控装机。
#
# 格式：`<文件名> <处置> # <理由>`。理由必须有：一条没有理由的处置就是下一
# 个没人知道的洞。处置只有三个取值：
#   deliver  —— 正常交付。理由写这个文件是干什么的。
#   exempt   —— 永不交付（写清为什么它**不能**交付，而不是"暂时不想"）。
#   backends —— 由 BACKENDS 开关决定（日志/时序明细后端那两个）。
#
# 未登记的 `*.yaml` 一律按「交付」处理。这是刻意的失效方向：漏登记的结果是
# 它被交付（看得见），而不是被静默跳过（看不见）——静默不交付正是这条路要
# 修的缺陷。覆盖方向由门禁兜，运行时这一步只是兜底，遇到会记一条警告。
#
# 两类**不靠这张表**的不交付（代码里的不变式，不是表里的一条）：
#   - 集群级 kind（Namespace）与治理面（ResourceQuota/LimitRange）：循环的
#     SA 只有命名空间级 Role，apply 必然被拒；由安装面管理。
#   - 授权面（Role/RoleBinding）与 Secret：前者是「一份清单能给自己长权限
#     就等于权限可以自我扩张」，后者是零带外凭证红线。两者一律只在安装期
#     交付，循环读到时会在日志里点名。
#   - 需要 monitoring.coreos.com CRD 的清单（ServiceMonitor / PodMonitor）：
#     由消费面自己从文件内容的 kind 判出来、排在指标栈之后应用。写成名单就
#     会漏掉新加的那个。

01-namespace.yaml deliver # 命名空间本身与它的配额/默认上限；集群级，只在安装期落地
02-networkpolicy.yaml exempt # 首条策略对 monitoring 全体 Pod 做 ingress 默认拒绝，而放行来源按 Pod 标签匹配；hostNetwork 模式的 ingress-nginx 源地址是节点 IP，匹配不上，会把反代流量整条拦掉。生产形态（controller 非 hostNetwork）再启用
03-grafana-secrets.yaml exempt # Grafana 管理员 Secret 根本不在清单里（安装期随机生成）；这个文件留下的是一条**没有任何 chart 引用**的占位 webhook，真值是带外凭证——交付它只可能把真人填的值覆盖成占位串
04-servicemonitor-cogneva.yaml deliver # 主服务（网关/进化 Pod）的指标抓取目标
05-podmonitor-cogneva.yaml exempt # 与 04-servicemonitor-cogneva.yaml 是二选一的替代方案，两个都应用就是双份抓取
07-ingress-monitoring.yaml deliver # Prometheus / Grafana / Alertmanager 的对外入口
08-servicemonitor-gateway.yaml deliver # 安全网关的指标抓取目标（与 04 是不同服务、不是替代关系）
09-clickhouse.yaml backends # 时序明细后端，只有开了日志/明细后端才装
10-loki.yaml backends # 日志后端，同上
11-podmonitor-redis.yaml deliver # Redis 的 AOF 修复明细导出（sidecar 暴露 /metrics），自发现规则的数据来源
12-stack-convergence-rbac.yaml deliver # 授权面：让收敛循环能 apply 上面这些；只能安装期交付（循环按 kind 不应用 Role/RoleBinding），这一行说的是安装期的处置
13-scrapeconfig-host-readings.yaml deliver # 宿主侧各面读数的唯一抓取目标（一个进程一个端口，面由 scripts/data/host-readings.tsv 决定）；生产者不在集群、也不在镜像里，目标由 install.sh 给本机节点打标选出
15-prometheusrule-host-readings.yaml deliver # 读宿主侧序列的全部规则：通道自身（生产者死了／读不到输入／整条抓不到）与各面读完自己那几格判词后要人动手的那几条；同一条规则里不合并修法不同的两态，逐组注释写明哪一格归谁。告警镜像那四条的四格判词另有夹具让 Prometheus 规则引擎真跑一遍（deploy/scripts/tests/alert-mirror-alert-rules.test.sh）
16-recordingrules-face-first-readings.yaml deliver # 面表里「按名字取、且名字本身就是一条能算出来的 PromQL」的第一条读数，由 Prometheus 自己算出来发布（`资源管理` 的 buildgate_refused_by_what）；宿主脚本那条只留细节
17-prometheusrule-acceptance-census.yaml deliver # 验收普查的消费者：stale>0、读数整条不见、读数停更三条分开；夹具让 Prometheus 规则引擎真跑一遍（deploy/scripts/test-acceptance-census-alert-rules.sh）
18-podmonitor-postgres.yaml deliver # postgres 读数边车的抓取目标：数据库是唯一独占盘又能把所有面一起拖慢的组件，此前一条读数都没有
18-servicemonitor-storage.yaml deliver # 向量库自身的 /metrics（qdrant 自带端点，不为读它再装 exporter 进程）
18-servicemonitor-ingress.yaml deliver # 入口代理的 /metrics：traefik 与 ingress-nginx 两份选择器都交付，匹配不到时不产生目标（见文件头注），因此同一份清单在两种入口形态上都安全
19-blackbox-exporter.yaml deliver # 可达性探针本体（ConfigMap + Deployment + Service）：入口、代码托管 API 与证书剩余天数在这里才有读数
20-prometheusrule-process-census.yaml deliver # 进程采集器自己的活体：一台节点停了（按节点的上报计数不再增长）与一台都没通过（那一族里没有 node 非空的序列）分开判；采集器停了在拓扑面上只表现为每格写着「这一拍没有它」，没有别的会红
21-prometheusrule-build-cache.yaml deliver # 构建缓存越过自己那个界的两个消费者：够不着（回收跑过、删完了仍高于界 ⇒ 改界或腾卷）与连续多趟没收回（槽一直被占、没人收）；此前这条读数只有面板，没有任何规则读它
22-prometheusrule-code-debt.yaml deliver # 代码欠账登记与公开树分家的消费者：判的是另一棵仓的树，判决此前只挂在下一个要在这边提交的人身上——那个模块的作者从来跑不到这道门；三天里让三个不相干的人代付过
24-prometheusrule-debt-edge.yaml deliver # 依赖边钩子自己失效时的消费者：那道钩子判不了就放行（没有 python3／抽不出索引／门退 3／cargo metadata 跑不动），于是钩子坏掉的时候每一次提交仍然绿，唯一痕迹是账上多一行 unmeasured；判不了用 6h 窗口而不是 >0（账只追加、计数降不回去，>0 会常亮到有人清账，而常亮的告警一天之内就会被关掉），坏行用 >0（持续状态，清走才消失）；夹具让 Prometheus 规则引擎真跑一遍（deploy/scripts/tests/debt-edge-alert-rules.test.sh）
25-prometheusrule-project-control.yaml deliver # 项目面（任务管理）覆盖率读数的消费者：`cogneva_project_control_unmeasured_total` 此前一格面板之外没有任何规则读，于是「这一轮量不了」与「一切正常」在告警面上同形。只留一格 `no_baseline`（计划基线表整张读不出来，按 6h 窗口判，计数器只增不减所以不能按 >0 判）；另外两格随成本指数一起去掉了——token 账读不到只影响成本绩效，而成本绩效不再有任何读者。覆盖率那几格仍只发读数不接判据（现网量过：已经开工却缺基线的 52 行里 2/3 落在样本不足的种类上，那是冷启动人口，按电平判就是一条永不熄灭的红；它的判据要等估算器把「因没样本而跳过」按种类记成计数器）
26-prometheusrule-dispatch-hold.yaml deliver # 派发器「留住没写判据的行」这条规则的消费者：留住是安全的一半（行仍 pending、仍看板上），但它在读数上与「队列本来就安静」同形——`pending` 那格照样有数，派发器自己的日志每进程每种只打一次。判据接在 `cogneva_tasks_readings{readout="held_unstated_rows"}` 上，取「连续 2 小时非零」而不是「非零」：回填每 5 分钟一趟、一趟 400 行，一次性回填在半小时上下清空，按非零判会让部署后那次回填当场点亮一条没有任何动作可做的红
27-log-collector.yaml backends # 节点级日志采集：每节点一个 DaemonSet（Grafana Alloy——promtail 自 2025-03 停维护，3.4.1 在本集群 pod 发现零目标），把 cogneva 命名空间里**不自推**的容器（第三方镜像：库/缓存/向量库/镜像仓库/边车）的标准输出送进 Loki。自推的容器由 Pod 标签 cogneva.io/logs: self 挡在外面，否则同一行进两遍；init 容器不挡（它们只有 stdout 一条路，而按 Pod 标签过滤的采集器做不到这一分）。没有日志后端时它无处可推，所以跟 Loki 同一个开关
28-prometheusrule-log-collector.yaml backends # 27 自己的活体：采集器停了以后 Loki 与面板都不显示异常，只表现为「第三方容器的日志不再增长」——与「没有容器在说话」同形。就绪数少于应调度数＝有节点没跑；整个 DaemonSet 不见＝前一条返回空集不响，由 absent 那条喊，且挂 Loki 在场的条件（BACKENDS=0 时缺席是对的）；第三条读采集器自己的「有目标可跟」读数，抓的是 promtail 那种「Pod Running、一行也不采」的静默失效（2026-11-03 实测过一次）；第四条读往 Loki 写时被丢掉的行数——沉掉的行在 Loki 那边只是「少了几行」
29-podmonitor-log-collector.yaml deliver # 28 里第三、四条判据的抓取目标：采集器自己导出的「跟了几个文件」与「丢了多少行」。没有它那两条规则读的序列永远不存在，而「不存在」看起来和「没发生」一样
"#,
    },
];
