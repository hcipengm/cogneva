//! Generated deployment asset group — owned by the typed renderer.
#![allow(clippy::all)]

use super::ObservabilityFile;

pub(super) const FILES: &[ObservabilityFile] = &[ObservabilityFile {
    path: r#"patroni/patroni.yaml"#,
    contents: r#"# Patroni + PostgreSQL on the Kubernetes API as DCS (no external etcd).
# The image is built from ./Dockerfile (postgres:16-alpine + patroni[kubernetes])
# and pushed to the site registry as localhost:30500/patroni:16.
# Credentials are placeholders on purpose: create the patroni-credentials
# Secret with real random values before applying; the pod renders the config
# from the Secret at start.
apiVersion: v1
kind: ServiceAccount
metadata: {name: patroni, namespace: cogneva}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: {name: patroni, namespace: cogneva}
rules:
  - apiGroups: [""]
    resources: [endpoints, configmaps, pods]
    verbs: [get, list, watch, create, update, patch, delete]
  - apiGroups: [""]
    resources: [services]
    verbs: [get, list, watch, create, update, patch]
  # Patroni 4 stores the leader lock in a Lease, not only in endpoint
  # annotations; without this the lock is refused and nobody bootstraps.
  - apiGroups: ["coordination.k8s.io"]
    resources: [leases]
    verbs: [get, list, watch, create, update, patch, delete]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata: {name: patroni, namespace: cogneva}
roleRef: {apiGroup: rbac.authorization.k8s.io, kind: Role, name: patroni}
subjects:
  - {kind: ServiceAccount, name: patroni, namespace: cogneva}
---
apiVersion: v1
kind: Secret
metadata: {name: patroni-credentials, namespace: cogneva}
type: Opaque
stringData:
  superuser-password: "REPLACE_SUPERUSER"
  replication-password: "REPLACE_REPLICATION"
  rewind-password: "REPLACE_REWIND"
---
apiVersion: v1
kind: ConfigMap
metadata: {name: patroni-config, namespace: cogneva}
data:
  patroni.yml: |
    scope: cogneva-pg2
    namespace: cogneva
    name: __PATRONI_NAME__
    kubernetes:
      labels:
        application: patroni
        cluster-name: cogneva-pg2
      role_label: role
      use_endpoints: false
      pod_ip: __POD_IP__
      ports:
        - {name: postgresql, port: 5432}
        - {name: patroni, port: 8008}
    bootstrap:
      dcs:
        ttl: 30
        loop_wait: 10
        retry_timeout: 10
        maximum_lag_on_failover: 1048576
        synchronous_mode: true
        postgresql:
          parameters:
            max_connections: 200
            unix_socket_directories: /tmp
      initdb:
        - encoding: UTF8
        - data-checksums
    postgresql:
      listen: 0.0.0.0:5432
      connect_address: __POD_IP__:5432
      data_dir: /var/lib/postgresql/pgdata
      pg_hba:
        - local all all trust
        - host all all 0.0.0.0/0 md5
        - host replication replicator 0.0.0.0/0 md5
        - host replication replicator ::/0 md5
      authentication:
        superuser:
          username: postgres
          password: __SUPERUSER__
        replication:
          username: replicator
          password: __REPLICATION__
        rewind:
          username: rewind_user
          password: __REWIND__
    restapi:
      listen: 0.0.0.0:8008
      connect_address: __POD_IP__:8008
---
apiVersion: v1
kind: Service
metadata: {name: patroni-headless, namespace: cogneva}
spec:
  clusterIP: None
  publishNotReadyAddresses: true
  selector: {application: patroni, cluster-name: cogneva-pg2}
  ports:
    - {name: postgresql, port: 5432, targetPort: postgresql}
    - {name: patroni, port: 8008, targetPort: patroni}
---
apiVersion: v1
kind: Service
metadata: {name: cogneva-pg2, namespace: cogneva}
spec:
  # No selector: Patroni owns this Service's Endpoints and points them at the
  # leader. A selector would let the endpoints controller overwrite them.
  ports:
    - {name: postgresql, port: 5432, targetPort: postgresql}
    - {name: patroni, port: 8008, targetPort: patroni}
---
apiVersion: apps/v1
kind: StatefulSet
metadata: {name: patroni, namespace: cogneva}
spec:
  serviceName: patroni-headless
  replicas: 2
  podManagementPolicy: Parallel
  selector:
    matchLabels: {application: patroni, cluster-name: cogneva-pg2}
  template:
    metadata:
      labels: {application: patroni, cluster-name: cogneva-pg2}
    spec:
      serviceAccountName: patroni
      nodeSelector:
        cogneva.site: server
      affinity:
        podAntiAffinity:
          preferredDuringSchedulingIgnoredDuringExecution:
            - weight: 100
              podAffinityTerm:
                topologyKey: kubernetes.io/hostname
                labelSelector:
                  matchLabels: {application: patroni}
      securityContext: {runAsUser: 70, runAsGroup: 70, fsGroup: 70}
      containers:
        - name: patroni
          image: localhost:30500/patroni:16
          imagePullPolicy: IfNotPresent
          command:
            - sh
            - -c
            - |
              sed -e "s|__POD_IP__|$PATRONI_KUBERNETES_POD_IP|g" \
                  -e "s|__PATRONI_NAME__|$PATRONI_NAME|g" \
                  -e "s|__SUPERUSER__|$PATRONI_SUPERUSER_PASSWORD|g" \
                  -e "s|__REPLICATION__|$PATRONI_REPLICATION_PASSWORD|g" \
                  -e "s|__REWIND__|$PATRONI_REWIND_PASSWORD|g" \
                  /etc/patroni/patroni.yml > /tmp/patroni.yml
              exec patroni /tmp/patroni.yml
          env:
            - {name: PATRONI_NAME, valueFrom: {fieldRef: {fieldPath: metadata.name}}}
            - {name: PATRONI_KUBERNETES_NAMESPACE, value: cogneva}
            - {name: PATRONI_KUBERNETES_POD_IP, valueFrom: {fieldRef: {fieldPath: status.podIP}}}
            - {name: PATRONI_SUPERUSER_PASSWORD, valueFrom: {secretKeyRef: {name: patroni-credentials, key: superuser-password}}}
            - {name: PATRONI_REPLICATION_PASSWORD, valueFrom: {secretKeyRef: {name: patroni-credentials, key: replication-password}}}
            - {name: PATRONI_REWIND_PASSWORD, valueFrom: {secretKeyRef: {name: patroni-credentials, key: rewind-password}}}
          ports:
            - {name: postgresql, containerPort: 5432}
            - {name: patroni, containerPort: 8008}
          # 探针预算显式给出：kubelet 默认 timeoutSeconds 1 秒、failureThreshold 3 次，
          # 共址构建时节点负载会把默认值判成失败。与 chart 的 healthProbes.readiness 取同一对值。
          readinessProbe:
            timeoutSeconds: 10
            failureThreshold: 6
            httpGet: {path: /readiness, port: patroni}
            periodSeconds: 10
            timeoutSeconds: 10
            failureThreshold: 6
          resources:
            requests: {cpu: 100m, memory: 256Mi}
            limits: {cpu: 1, memory: 1Gi}
          volumeMounts:
            - {name: data, mountPath: /var/lib/postgresql}
            - {name: config, mountPath: /etc/patroni}
      volumes:
        - name: config
          configMap: {name: patroni-config}
  volumeClaimTemplates:
    - metadata:
        name: data
        labels:
          # 数据库卷的身份：清扫与容量回路按这个标签找库的卷，不写死名字——
          # Patroni 每个实例一张 claim（data-patroni-0/1），序号随迁移变。
          cogneva.io/database-volume: "true"
      spec:
        accessModes: ["ReadWriteOnce"]
        storageClassName: local-path-hot
        resources: {requests: {storage: 10Gi}}
---
# External access for clients that do not live in the cluster: the chart's
# postgres Service is repointed at the same primary by the cutover, and this
# NodePort keeps the port those clients already use.
apiVersion: v1
kind: Service
metadata: {name: postgres-nodeport, namespace: cogneva}
spec:
  type: NodePort
  selector: {application: patroni, cluster-name: cogneva-pg2, role: primary}
  ports:
    - {name: postgres, port: 5432, targetPort: 5432, nodePort: 30432}
"#,
}];
