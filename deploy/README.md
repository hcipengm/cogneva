# Cogneva Deployment Guide

Cross-platform deployment instructions for Linux (systemd), macOS (launchd), and Windows Service.

**多站集群部署终态的唯一正本见 [`docs/multi-site-autonomous-deployment.md`](../docs/multi-site-autonomous-deployment.md)**（元启动、真自治、全进化）：
存在源码 CI 绿版本时自动对齐、构建、部署到全部站点；代码、构建、部署禁止硬编码与手工手动，
满足无界、无损、唯一事实源正本、第一时间持久化存储，并在任意场景环境普适收敛。

**正常使用只跑元启动**（仓库根 `bootstrap.sh` / Windows `bootstrap.ps1`）。K8s 应用拓扑的
唯一正本是 `crates/cogneva/src/render/` 的 typed renderer；`deploy/rendered/<profile>/`
是写入方在读取/目标 rev 时现场渲染出的交付树（不进仓）。应用与观测栈清单的唯一正本
都是 typed renderer；仓库不再保存任何手写 YAML 清单/values/夹具，也不保存渲染器派生的
静态清单或静态 PV/PVC，也不再保留退场占位目录。

| 目录 | 角色与消费方 |
|---|---|
| **`assets/`** | 已退场：配置/prompts 在根 `config/` 与 `prompts/`，evolution/registry/资源治理默认值由渲染器代码持有并现场生成 |
| **`rendered/<profile>/`** | 渲染器现场生成的应用交付树；不进仓。读者用 `deploy/scripts/lib/rendered-cache.sh --ensure` 或 `render-deploy.sh --out` 生成 |
| **`observability/`** | 渲染器现场生成的观测栈清单/values/夹具/宿主单元/运维脚本/基线；不进仓 |
| **`site-overlays/`** | 已清空：宿主文档挂载能力由渲染器/输入推导，不再保留手写 kustomize overlay |
| **`runtime-pods.yaml`** | 已迁入渲染器：生成到 `deploy/observability/runtime-pods.yaml` 供网络策略/可达性门禁读取 |
| **`scripts/`** | 渲染、门禁、初始化与运维工具脚本 |
| **`systemd/` / `launchd/`** | 已迁入渲染器：生成到 `deploy/observability/ops/units/` |

关键脚本：

| 脚本 | 功能 |
|---|---|
| `render-deploy.sh` | 调用 typed renderer 现场渲染 profile 与观测栈树；不读手写模板、不回写静态清单 |
| `lib/rendered-cache.sh` | 读方现场生成/刷新 `deploy/rendered/`（摘要命中则复用） |
| `check-rendered-trees.sh` | 判「仓里没有渲染产物，且每个 profile 都能现场渲染出来」 |
| `check-deploy-parity.sh` | 判静态树无派生副本/无静态 PV、PVC，且现场渲染的每个 profile 非空、无重名、无 Secret |
| `sync-static-manifests.sh` | 静态树退场门禁（`--check`）：禁止渲染派生清单、kustomization、静态 PV/PVC 回到 `deploy/k3s`、`deploy/k8s`、`deploy/observability/monitoring` |
| `rollback.sh` | 按目标 rev 现场渲染该 rev 的 `deploy/rendered/<profile>/`（旧 rev 有提交产物时读旧字节）并 apply |
| `init-secrets.sh` | 安装时随机生成内部密钥（幂等不覆盖），Secret 不经清单 apply |

## Kubernetes

**正常使用只需跑元启动**（仓库根 `bootstrap.sh` / Windows `bootstrap.ps1`）：
它探测集群发行版（K3s / 标准 K8s）、节点数、默认 StorageClass，自动选 profile
并完成密钥初始化、现场渲染与部署。投递只有一条路：按目标 rev 用 typed renderer
现场渲染出 `deploy/rendered/<profile>/`，再 `kubectl apply`；仓里不再存在另一套
静态清单或 Helm chart 副本。

元启动内部使用的流程（无需人工执行；CI / 自动化流水线可直接复用）：

```bash
bash deploy/scripts/init-secrets.sh                     # 幂等随机生成内部密钥
bash deploy/scripts/lib/rendered-cache.sh --ensure       # 用 typed renderer 现场生成 deploy/rendered/（不提交）
kubectl apply -f deploy/rendered/k3s-single/            # 或 k3s-multi / k8s-standard
```

三种 profile：`k3s-single`（单节点 K3s，local-path 存储、hostPath git-remote、
挂宿主 k3s 二进制）、`k3s-multi`（多节点 K3s，git-remote 走 PVC）、
`k8s-standard`（标准 K8s：不建 K3s 专有 StorageClass、PVC 跟随集群默认 SC、
containerd socket `/run/containerd`、不挂宿主 kubectl；前置：集群须有默认
StorageClass，如 Longhorn）。渲染检查：`bash deploy/scripts/render-deploy.sh --out /tmp/rendered`
后核对 `/tmp/rendered/<profile>/`，或跑 `bash deploy/scripts/check-rendered-trees.sh`。

拓扑行为（后端是否随部署、进化 worker 与中央 bare 仓库供给方式、沙盒执行器与节点镜像
构建 DaemonSet、各卷 StorageClass、GitOps 拉取端 Pod 内 kubectl、webhook 入口、
Ingress 形态、沙盒出站隔离）由 `crates/cogneva/src/render/` 与 profile 输入决定，
细节读渲染器与根 `config/`、`prompts/`；内部密钥由 init-secrets.sh 在安装时随机生成。

> **维护者注意**：应用拓扑唯一权威源是 `crates/cogneva/src/render/` 的 typed renderer；`deploy/rendered/` 现场生成不进仓，仓库不保留静态清单副本，交付门禁见 `deploy/scripts/check-deploy-parity.sh` 与 `sync-static-manifests.sh`。

### 升级与回滚（由元启动与部署器自治，不手工操作）

多站集群的正常升级与回滚**不是手工流程**，按 [`docs/multi-site-autonomous-deployment.md`](../docs/multi-site-autonomous-deployment.md) 由部署器自动完成：

- 存在源码 CI 绿版本时，部署器自动对齐该版本，按站点供给路径构建/分发镜像并滚动全部站点；已被选中的在飞版本先完成自己的站点供给与滚动，再追下一版。
- 正常升级不手工 `kubectl apply`、不手工投镜像、不手工暂停或删除部署 Job；元启动只需在首次安装或灾备重建时运行。
- 版本失败或撤回由部署器的滚动回滚与撤回钉自治收敛，回滚后仍自动对齐到已验绿的源码版本。

灾备/离线恢复时仍可显式执行下面这两条投递路径（它们不是正常升级入口）：

```bash
bash deploy/scripts/lib/rendered-cache.sh --ensure    # 用 typed renderer 现场生成 deploy/rendered/
kubectl apply -f deploy/rendered/<profile>/           # 仅首次安装 / 灾备重建
bash deploy/scripts/rollback.sh --to <目标 rev> [--apply --wait]  # 仅灾备或人工审计后的显式撤回
```

单位是**那一版渲染出来的 `deploy/rendered/<profile>/`**：如果那一版提交过渲染产物就直接读那些字节（重渲不会更忠实），没有就用目标 rev 的渲染器二进制现场渲染。它把拓扑送回那一版，不动数据（PVC、库里的行），也不改仓库。它拒绝往前/旁支的版本（那是变更，走评审），也拒绝渲染出来没有 yaml（apply 空目录会退出 0，读起来像回滚成功）。默认只打印计划，写集群要显式 `--apply`。


---

## Linux (systemd)

### Install

```bash
# 1. Copy binary
sudo mkdir -p /opt/cogneva
sudo cp target/release/cogneva /opt/cogneva/
sudo chmod +x /opt/cogneva/cogneva

# 2. Create directories
sudo mkdir -p /var/lib/cogneva-data /var/log/cogneva /run/cogneva /etc/cogneva

# 3. Install service unit
sudo cp deploy/observability/ops/units/systemd/cogneva.service /etc/systemd/system/
sudo systemctl daemon-reload

# 4. Start & enable
sudo systemctl start cogneva
sudo systemctl enable cogneva
```

### Uninstall

```bash
sudo systemctl stop cogneva
sudo systemctl disable cogneva
sudo rm /etc/systemd/system/cogneva.service
sudo systemctl daemon-reload
```

### Operations

```bash
sudo systemctl status cogneva
sudo systemctl restart cogneva
sudo systemctl stop cogneva
sudo journalctl -u cogneva -f
```

### Offsite copy (restic)

The backup CronJob writes packages to a local-path volume and, if `backup.offsiteHostPath`
is set, to a second directory **on the same host**. Neither survives the machine. This
unit pushes that directory to an encrypted restic repository on another machine:

```bash
sudo deploy/scripts/install-backup-offsite.sh \
    s3:https://your-bucket.example/cogneva /root/offsite-secrets /var/lib/cogneva-offsite
```

`/root/offsite-secrets` holds the plaintext `restic-password` (and `aws-access-key-id` /
`aws-secret-access-key` for S3-compatible backends). The installer encrypts each into
`/etc/cogneva/credentials/*.cred` with `systemd-creds`, deletes the plaintext, and installs
`cogneva-backup-offsite.{service,timer}`. At runtime the repository password exists only in
`$CREDENTIALS_DIRECTORY` (a tmpfs owned by the process) — never on disk, never in the
package, never in a Pod. Each credential directive in the unit carries its own
`# cred:` line — the permission the source file must have, who can rotate it, and why
it may stay on the host at all. `deploy/scripts/check-host-credential-surface.sh`
reddens when a directive has no such line (or a line has no directive), and CI runs it.

The bucket key should be write-only for objects it did not create and should not carry
`DeleteObject`: a compromised host must not be able to erase the copies that outlive it.

---

## macOS (launchd)

### Install

```bash
# 1. Copy binary
sudo mkdir -p /Applications/cogneva
sudo cp target/release/cogneva /Applications/cogneva/

# 2. Create directories
mkdir -p ~/Library/Application\ Support/cogneva-data
mkdir -p ~/Library/Logs/cogneva
mkdir -p ~/Library/Preferences/cogneva

# 3. Edit plist (replace $USER with your username) and install
sed "s/\$USER/$(whoami)/g" deploy/observability/ops/units/launchd/cogneva.plist > /tmp/cogneva.plist
cp /tmp/cogneva.plist ~/Library/LaunchAgents/com.cogneva.cogneva.plist

# 4. Load
launchctl load ~/Library/LaunchAgents/com.cogneva.cogneva.plist
launchctl start com.cogneva.cogneva
```

### Uninstall

```bash
launchctl stop com.cogneva.cogneva
launchctl unload ~/Library/LaunchAgents/com.cogneva.cogneva.plist
rm ~/Library/LaunchAgents/com.cogneva.cogneva.plist
```

### Operations

```bash
launchctl list | grep cogneva
launchctl start com.cogneva.cogneva
launchctl stop com.cogneva.cogneva
launchctl unload ~/Library/LaunchAgents/com.cogneva.cogneva.plist
launchctl load ~/Library/LaunchAgents/com.cogneva.cogneva.plist
tail -f ~/Library/Logs/cogneva/cogneva.log
```

---

## Windows Service

### Install

Open PowerShell as **Administrator**:

```powershell
# 1. Create directories
New-Item -ItemType Directory -Force -Path "C:\ProgramData\cogneva"
New-Item -ItemType Directory -Force -Path "C:\ProgramData\cogneva-data"
New-Item -ItemType Directory -Force -Path "C:\ProgramData\cogneva\logs"

# 2. Copy binary
Copy-Item target\release\cogneva.exe C:\ProgramData\cogneva\

# 3. Create service
sc.exe create cogneva binPath= "C:\ProgramData\cogneva\cogneva.exe --service" start= auto

# 4. Start service
sc.exe start cogneva
```

### Uninstall

```powershell
sc.exe stop cogneva
sc.exe delete cogneva
```

### Operations

```powershell
# Status
sc.exe query cogneva

# Start / Stop / Restart
sc.exe start cogneva
sc.exe stop cogneva

# View logs (if logging to file is configured)
Get-Content "C:\ProgramData\cogneva\logs\cogneva.log" -Tail 50 -Wait

# Windows Event Viewer
# Applications and Services Logs -> cogneva
```

---

## Environment Variables (All Platforms)

| Variable | Description | Default |
|----------|-------------|---------|
| `SF_CONFIG_PATH` | Base config file path | Platform-specific |
| `SF_DATA_DIR` | Persistent data directory | Platform-specific |
| `SF_LOG_LEVEL` | Log level (trace/debug/info/warn/error) | `info` |
| `SF_PID_FILE` | PID file path | Platform-specific |
| `COGNEVA_ENV` | Environment suffix (e.g. `staging`) | `development` |
| `SF_REDIS_URL` | Redis connection URL | `redis://127.0.0.1:6379` |
