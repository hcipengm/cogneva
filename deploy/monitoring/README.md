# deploy/monitoring —— 手写外部监控栈参考

本目录的监控清单（Namespace、kube-state-metrics、node-exporter、Prometheus、Loki）是安装期
由 bootstrap 按需 apply 的**手写外部栈参考**，不是应用渲染器派生产物，也不属于
`crates/cogneva/src/render/` 的应用拓扑。仓库全局已清退静态 PV/PVC：这里的持久化卷均为
emptyDir，长期数据由集群外监控栈（`deploy/k3s/observability/` 的 Helm values 与 CRD 清单）
承担。
