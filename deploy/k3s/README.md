# deploy/k3s —— 只保留手写输入、例子与宿主脚本

## 拓扑正本在哪

应用拓扑的**唯一正本**是 `crates/cogneva/src/render/` 的 typed renderer（与
`crates/cogneva/src/render_manifests.rs` 的交付流）。交付、元启动与 GitOps 都在读取/目标
rev 时**现场渲染**出 `deploy/rendered/<profile>/`（`deploy/scripts/lib/rendered-cache.sh --ensure`
或 `deploy/scripts/render-deploy.sh --out DIR`），然后 apply 那份字节。

本目录**不再保存任何渲染器派生的静态清单**（Deployment / StatefulSet / Service / ConfigMap /
RBAC / CronJob / NetworkPolicy / HPA / Ingress / kustomization），也不保存静态
PersistentVolume / PersistentVolumeClaim。仓库不留第二份拓扑副本；`deploy/scripts/sync-static-manifests.sh --check`
与 `deploy/scripts/check-deploy-parity.sh` 判它们没有回来、且现场渲染链跑得通。

## 保留项（每一项都不是渲染器派生产物）

| 路径 | 为什么保留、为什么不是渲染器派生 |
|---|---|
| `observability/helm/*.yaml` | 可观测性栈（kube-prometheus-stack 等）的 Helm values，是外部栈的手写输入；不由应用渲染器生成。 |
| `observability/manifests/*.yaml` | 观测栈手写 CRD/清单（PrometheusRule、ServiceMonitor、PodMonitor、LogCollector 等）与安装期脚本输入；由 `observability/scripts/install.sh` 与收敛循环交付，应用渲染器不生成。 |
| `observability/tests/*.yaml` | 告警规则的 promtool 夹具，手写证明数据。 |
| `observability/scripts/*.sh` | 观测栈安装/卸载/轮换脚本，手写运维工具。 |
| `observability/traefik-metrics-helmchartconfig.yaml` | K3s Traefik metrics 的手写 HelmChartConfig 输入。 |
| `examples/secret.yaml` | Secret 键结构示例（值全空，永不直接 apply），手写例子。 |
| `ingress-nginx-values.yaml` | ingress-nginx controller 的可选手写 Helm values 参数集；当前集群默认走 K3s traefik，不由应用渲染器生成。 |
| `swap-image.sh` / `pull-upstream-main.sh` / `sync-git-remote.sh` | 宿主侧换版/同步/救援操作脚本，不是 K8s 清单；`swap-image.sh` 需要结构清单时会现场渲染。 |
| `cogneva-upstream-pull.service` / `.timer` | 宿主 systemd 单元，手写运维参考。 |
| `README.md` | 本说明。 |

Kustomize overlay（宿主文档挂载）在 `deploy/site-overlays/host-documents/`，它的基座指向
现场生成的 `deploy/rendered/k3s-single/`；使用前先跑 `rendered-cache.sh --ensure`。
