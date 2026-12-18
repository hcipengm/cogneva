# deploy/monitoring —— 目录已退场

原先的手写外部监控栈清单（Namespace / kube-state-metrics / node-exporter / Prometheus /
Loki）与静态 PVC 已从仓库清退。监控栈清单由 `crates/cogneva/src/render/observability/`
在读取时生成到 `deploy/observability/monitoring/`（gitignore，不落仓），bootstrap 的
`deploy_monitoring` 直接应用该渲染结果。本目录只保留本说明。
