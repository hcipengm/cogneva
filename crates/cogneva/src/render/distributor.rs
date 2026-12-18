//! 多节点镜像分发器的 typed 构造：bootstrap 在节点导入镜像前借用这一份模板。
//!
//! 模板字节由渲染器代码持有，安装期按命名空间、busybox 镜像与镜像 tag 推导出
//! 最终清单；仓库里不再保留手写 YAML 模板副本。

/// 原始模板（未替换占位符），供证明与契约测试读取。
pub const TEMPLATE: &str = r#"# census-keep: shapes=deploy-numbers — 部署清单里的数是部署自己的声明：它写在生效的那一处，改它只改这一次部署，不是代码里看不见的默认；由部署面本身兜住
# Cogneva K8s 多节点镜像分发器（常设、可重入）。
# 用途：多节点集群里 `ctr images import` 只覆盖单节点；DaemonSet 让每个节点的
# containerd 都预导入 localhost/cogneva:local 作暖缓存（工作负载实际 pin
# localhost:30500/cogneva:local 从集群内 registry 拉取，元启动节点负责把同镜像
# 播种进 registry；节点已有 blob 时拉取零流量）。
# 流程：镜像服务 Deployment 承载 tar.gz → DaemonSet 每节点下载并用宿主 ctr 导入
# 宿主 containerd → readiness 探针上报完成。
# 增量升级：kubectl cp 新 tar 覆盖 → kubectl -n cogneva rollout restart
# daemonset/cogneva-image-distributor（emptyDir 重建，重新下载导入新 tag）。
# deploy/scripts/distribute-image.sh 封装了上述升级流程。
# __BUSYBOX_IMAGE__ 由 bootstrap 按网络模式替换（CN 走 daocloud 镜像）。
# 镜像服务必须是 Deployment 而非裸 Pod：裸 Pod 被驱逐（如节点磁盘压力）后
# 无控制器重建，分发器会随之永久 CrashLoop（2026-09-14 实证）。
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva-image-server
  namespace: __NAMESPACE__
  labels:
    app: cogneva-image-server
spec:
  replicas: 1
  # emptyDir 不跨 Pod 共享，滚动无意义
  strategy:
    type: Recreate
  selector:
    matchLabels:
      app: cogneva-image-server
  template:
    metadata:
      name: cogneva-image-server
      labels:
        app: cogneva-image-server
    spec:
      containers:
        - name: httpd
          image: __BUSYBOX_IMAGE__
          command: ["sh", "-c", "httpd -f -p 8080 -h /share"]
          ports:
            - containerPort: 8080
          volumeMounts:
            - name: share
              mountPath: /share
          readinessProbe:
            # 不能用 httpGet：/share 为空时 busybox httpd 对 / 返回 404，
            # 而镜像包要等 Ready 后才 cp 进来——会死锁。端口通即代表 httpd 已起
            tcpSocket:
              port: 8080
            initialDelaySeconds: 1
            periodSeconds: 2
            # 预算必须显式给：kubelet 默认 timeoutSeconds 1 秒 / failureThreshold 3 次，
            # 省略即按空闲节点取值。共址构建把节点 load 拉到 20+ 时，连 3 秒的上限都被击穿过
            # （redis 探针曾因此被判死重启）；端口探测一旦假阴性，分发器在别的节点上就等不到端点。
            # 超时特意大于周期：健康时节奏仍是 2 秒，只是忙时单次最多等 10 秒。
            timeoutSeconds: 10
            failureThreshold: 6
          resources:
            # 显式声明极小资源：不声明会吃 LimitRange 默认值（500m/512Mi），
            # 命名空间 ResourceQuota 按业务负载+分发器开销总量设计，不能浪费
            requests:
              cpu: 10m
              memory: 16Mi
            limits:
              cpu: 100m
              memory: 64Mi
      volumes:
        - name: share
          emptyDir: {}
---
apiVersion: v1
kind: Service
metadata:
  name: cogneva-image-server
  namespace: __NAMESPACE__
spec:
  selector:
    app: cogneva-image-server
  ports:
    - port: 8080
      targetPort: 8080
---
apiVersion: apps/v1
kind: DaemonSet
metadata:
  name: cogneva-image-distributor
  namespace: __NAMESPACE__
spec:
  selector:
    matchLabels:
      app: cogneva-image-distributor
  template:
    metadata:
      labels:
        app: cogneva-image-distributor
    spec:
      tolerations:
        # 控制面节点也要能导入（taints 常见于自建/kubeadm 集群）
        - operator: Exists
      containers:
        - name: importer
          image: __BUSYBOX_IMAGE__
          env:
            - name: NODE_NAME
              valueFrom:
                fieldRef:
                  fieldPath: spec.nodeName
          command:
            - sh
            - -c
            - |
              set -e
              echo "[distributor] 下载镜像包..."
              # 镜像服务可能暂未就位（被驱逐重建中、tar 未注入）：常设设施
              # 不允许 CrashLoop 刷噪音，原地等而不是退出重进
              until wget -q -O /workspace/image.tar.gz http://cogneva-image-server.cogneva.svc:8080/image.tar.gz; do
                echo "[distributor] 镜像服务暂不可用，60s 后重试..."
                rm -f /workspace/image.tar.gz
                sleep 60
              done
              CTR=""
              # 优先独立的 ctr 符号链接（多调用二进制按 argv[0] 分发，直接调
              # ctr 最可靠；部分 k3s 构建不认 'k3s ctr' 子命令形式）
              for c in /host-local-bin/ctr /host-bin/ctr /host-obin/ctr /host-local-bin/k3s /host-obin/k3s; do
                [ -x "$c" ] && CTR="$c" && break
              done
              [ -n "$CTR" ] || { echo "[distributor] 宿主 ctr 二进制未找到"; exit 1; }
              # k3s 的 ctr 需要以 'k3s ctr' 形式调用
              case "$CTR" in
                */k3s) CTR="$CTR ctr" ;;
              esac
              SOCK=""
              for s in /run/k3s/containerd/containerd.sock /run/containerd/containerd.sock; do
                [ -S "$s" ] && SOCK="$s" && break
              done
              [ -n "$SOCK" ] || { echo "[distributor] containerd socket 未找到"; exit 1; }
              echo "[distributor] 用 $CTR 经 $SOCK 导入镜像..."
              $CTR --address "$SOCK" -n k8s.io images import /workspace/image.tar.gz
              $CTR --address "$SOCK" -n k8s.io images ls -q | grep -q '^localhost/cogneva:local$' \
                || { echo "[distributor] 导入后标签校验失败"; exit 1; }
              # 补不可变版本 tag（:local 是浮动签），仅供版本追溯；部署面
              # pin 的是集群 registry 的 localhost:30500/cogneva:local，不依赖此 tag。
              # __IMAGE_TAG__ 由 bootstrap 渲染替换。
              $CTR --address "$SOCK" -n k8s.io images tag localhost/cogneva:local localhost/cogneva:__IMAGE_TAG__ 2>/dev/null \
                && echo "[distributor] 已打版本标签 localhost/cogneva:__IMAGE_TAG__" \
                || echo "[distributor] 警告: 版本标签打标失败（不影响部署）"
              rm -f /workspace/image.tar.gz
              touch "/workspace/done-${NODE_NAME}"
              echo "[distributor] 节点 $NODE_NAME 导入完成"
              sleep infinity
          volumeMounts:
            - name: workspace
              mountPath: /workspace
            - name: containerd-sock-k3s
              mountPath: /run/k3s/containerd
            - name: containerd-sock-generic
              mountPath: /run/containerd
            - name: host-bin
              mountPath: /host-bin
              readOnly: true
            - name: host-local-bin
              mountPath: /host-local-bin
              readOnly: true
            - name: host-obin
              mountPath: /host-obin
              readOnly: true
          readinessProbe:
            exec:
              command:
                - sh
                - -c
                - test -f /workspace/done-${NODE_NAME}
            initialDelaySeconds: 5
            periodSeconds: 5
            # 同上的理由：exec 探针走本地 shell，忙时起进程本身就要数秒
            timeoutSeconds: 10
            failureThreshold: 6
          resources:
            requests:
              cpu: 50m
              memory: 64Mi
            limits:
              # 显式 cpu 上限：缺省会被 LimitRange 补成 500m，多节点下
              # 叠加超过命名空间配额余量（2026-08-04 实测配额打满拒绝调度）
              cpu: 200m
              memory: 1Gi
      volumes:
        - name: workspace
          emptyDir: {}
        - name: containerd-sock-k3s
          hostPath:
            path: /run/k3s/containerd
            type: DirectoryOrCreate
        - name: containerd-sock-generic
          hostPath:
            path: /run/containerd
            type: DirectoryOrCreate
        - name: host-bin
          hostPath:
            path: /usr/bin
            type: Directory
        - name: host-local-bin
          hostPath:
            path: /usr/local/bin
            type: Directory
        # 部分安装形态 k3s 落在 /bin（如 rancher/k3s 容器镜像），/bin 常是
        # /usr/bin 的符号链接，hostPath 跟随符号链接，重复挂载无害
        - name: host-obin
          hostPath:
            path: /bin
            type: Directory
"#;

/// 推导这个集群/镜像组合下的镜像分发器清单：只替换三处环境输入，不改变结构。
pub fn render(namespace: &str, busybox_image: &str, image_tag: &str) -> String {
    TEMPLATE
        .replace("__BUSYBOX_IMAGE__", busybox_image)
        .replace("__NAMESPACE__", namespace)
        .replace("__IMAGE_TAG__", image_tag)
}
