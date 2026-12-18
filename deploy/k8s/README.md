# deploy/k8s —— 标准 K8s 集群周边基础设施参考

应用拓扑不在这里。应用工作负载由 `crates/cogneva/src/render/` 的 typed renderer 唯一构造；
标准 K8s 使用 `k8s-standard` profile 现场渲染到 `deploy/rendered/k8s-standard/`
（`deploy/scripts/lib/rendered-cache.sh --ensure` 或在目标 rev 现场渲染）。

本目录不再包含渲染器派生的应用静态清单，也不包含任何静态 PersistentVolume /
PersistentVolumeClaim（全局清退）。这里只保留手写的集群周边设施参考与例子：

| 路径 | 为什么保留、为什么不是渲染器派生 |
|---|---|
| `image-distributor.yaml` | 多节点镜像分发器模板，被 `crates/bootstrap/src/main.rs` 用 `include_str!` 内嵌；手写交付模板，应用渲染器不生成。 |
| `argocd.yaml` / `cert-manager.yaml` / `ingress-nginx.yaml` / `longhorn.yaml` / `metallb.yaml` / `velero.yaml` | 标准 K8s 集群周边设施的手写参考清单/安装说明；外部 Helm 安装后的配置示例，不由应用渲染器生成。 |
| `monitoring/*.yaml` | 旧外部监控栈的手写参考；不是渲染器产物，静态 PVC 已清退（卷改为 emptyDir）。 |
| `cogneva.service` | 裸机 systemd 参考单元（非容器路线）。 |
| `README.md` | 本说明。 |

旧的应用副本（`meilisearch.yaml` 等）和静态 PVC 已删除；不要把它们或渲染器派生的
Deployment/StatefulSet/Service/ConfigMap/RBAC/CronJob/NetworkPolicy/HPA/Ingress 再搬回本目录。
