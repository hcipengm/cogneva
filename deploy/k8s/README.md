# deploy/k8s —— 目录已退场

标准 K8s 周边基础设施（ArgoCD / cert-manager / ingress-nginx / Longhorn / MetalLB /
Velero / 旧监控栈）的手写静态清单已从仓库清退：它们既不是应用拓扑唯一正本
`crates/cogneva/src/render/` 的输出，也没有运行时消费者。镜像分发器模板已迁入
`crates/cogneva/src/render/distributor.rs` 由 bootstrap 按命名空间/镜像现场构造；所需
第三方组件由代码/安装动作按集群事实处理，仓库不再保留静态清单副本。本目录只保留本说明。
