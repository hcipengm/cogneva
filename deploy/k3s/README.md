# deploy/k3s —— 目录已退场

应用/观测/监控/宿主单元的唯一正本是 `crates/cogneva/src/render/` 的 typed renderer。
原先在此留存的宿主换版/同步脚本与 systemd 单元也已迁入渲染器资产，读取时生成到
`deploy/observability/ops/`（gitignore，不落仓）；本目录只保留本说明，不再保留任何
YAML、脚本、单元或静态清单。
