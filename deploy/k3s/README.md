# deploy/k3s —— 只保留宿主运维脚本与说明

## 拓扑正本在哪

应用拓扑与观测栈清单的**唯一正本**都是 `crates/cogneva/src/render/` 的 typed renderer
（与 `crates/cogneva/src/render_manifests.rs` 的交付流）。交付、元启动与 GitOps 都在读取/
目标 rev 时**现场渲染**出 `deploy/rendered/<profile>/` 与 `deploy/observability/`
（`deploy/scripts/lib/rendered-cache.sh --ensure` 或 `deploy/scripts/render-deploy.sh --out DIR`），
然后 apply 那份字节。

本目录**不再保存任何手写 YAML**（Deployment / StatefulSet / Service / ConfigMap / RBAC /
CronJob / NetworkPolicy / HPA / Ingress / kustomization / 观测栈清单 / values / 夹具），也
不保存静态 PersistentVolume / PersistentVolumeClaim。仓库不留第二份拓扑副本；
`deploy/scripts/sync-static-manifests.sh --check` 与 `deploy/scripts/check-deploy-parity.sh`
判它们没有回来、且现场渲染链跑得通。

## 保留项（非 YAML / 非渲染器派生产物）

| 路径 | 为什么保留 |
|---|---|
| `swap-image.sh` / `pull-upstream-main.sh` / `sync-git-remote.sh` | 宿主侧换版/同步/救援操作脚本，不是 K8s 清单；`swap-image.sh` 需要结构清单时会现场渲染。 |
| `cogneva-upstream-pull.service` / `.timer` | 宿主 systemd 单元，手写运维参考。 |
| `README.md` | 本说明。 |

观测栈的安装/卸载/轮换脚本在 `deploy/observability/scripts/`；观测栈清单、Helm values 与
promtool 夹具由渲染器生成到 `deploy/observability/{manifests,helm,tests}/`（gitignore，不落仓）。

Kustomize overlay（宿主文档挂载）在 `deploy/site-overlays/host-documents/`，它的基座指向
现场生成的 `deploy/rendered/k3s-single/`；使用前先跑 `rendered-cache.sh --ensure`。
