# Cogneva Deployment Guide

Cross-platform deployment instructions for Linux (systemd), macOS (launchd), and Windows Service.

**正常使用只跑元启动**（仓库根 `bootstrap.sh` / Windows `bootstrap.ps1`）。K8s 应用拓扑的
唯一正本是 `crates/cogneva/src/render/` 的 typed renderer；`deploy/rendered/<profile>/`
是写入方在读取/目标 rev 时现场渲染出的交付树（不进仓）。`deploy/k3s/` 与 `deploy/k8s/`
应用与观测栈清单的唯一正本都是 typed renderer；仓库不再保存任何手写 YAML 清单/values/夹具，也不保存渲染器派生的静态清单或静态 PV/PVC。

| 目录 | 角色与消费方 |
|---|---|
| **`assets/`** | 渲染输入：固定配置文档、prompts、evolution 配置、registry-sites、资源治理投影等；手写/字生输入，不是拓扑副本 |
| **`rendered/<profile>/`** | 渲染器现场生成的应用交付树；不进仓。读者用 `deploy/scripts/lib/rendered-cache.sh --ensure` 或 `render-deploy.sh --out` 生成 |
| **`observability/`** | 渲染器现场生成的观测栈清单/values/promtool 夹具；不进仓。安装/收敛/告警门禁都读这份生成树，`scripts/` 为观测栈安装脚本 |
| **`k3s/`** | 只留宿主换版/同步脚本与 systemd 单元；没有应用或观测栈 YAML 清单 |
| **`k8s/`** | 标准 K8s 集群周边基础设施的手写参考：`image-distributor.yaml`（bootstrap 内嵌模板）、longhorn/argocd/cert-manager/ingress-nginx/metallb/velero、旧监控参考、`cogneva.service`；没有应用拓扑、没有静态 PVC |
| **`monitoring/`** | 安装期外部监控栈的手写参考（无静态 PVC）；观测栈清单/values/夹具由渲染器现场生成到 `deploy/observability/`（不落仓） |
| **`site-overlays/`** | 安装期私有事实的 kustomize overlay（宿主文档挂载），基座指向现场生成的 `deploy/rendered/k3s-single/` |
| **`runtime-pods.yaml`** | 运行时创建的 Pod 标签登记，供网络策略/可达性门禁读取 |
| **`scripts/`** | 渲染、门禁、初始化与运维工具脚本 |
| **`systemd/` / `launchd/`** | 非容器宿主机部署参考 |

关键脚本：

| 脚本 | 功能 |
|---|---|
| `render-deploy.sh` | 调用 typed renderer 现场渲染所有 profile 到 `rendered/<profile>/` 或 `--out DIR`；不读手写模板、不回写静态清单 |
| `lib/rendered-cache.sh` | 读方现场生成/刷新 `deploy/rendered/`（摘要命中则复用） |
| `check-rendered-trees.sh` | 判「仓里没有渲染产物，且每个 profile 都能现场渲染出来」 |
| `check-deploy-parity.sh` | 判静态树无派生副本/无静态 PV、PVC，且现场渲染的每个 profile 非空、无重名、无 Secret |
| `sync-static-manifests.sh` | 静态树退场门禁（`--check`）：禁止渲染派生清单、kustomization、静态 PV/PVC 回到 `deploy/k3s`、`deploy/k8s`、`deploy/monitoring` |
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
细节读渲染器与 `deploy/assets/`；内部密钥由 init-secrets.sh 在安装时随机生成。

> **维护者注意**：应用拓扑唯一权威源是 `crates/cogneva/src/render/` 的 typed renderer；`deploy/rendered/` 现场生成不进仓，`deploy/k3s/` 不再保留静态清单副本，交付门禁见 `deploy/scripts/check-deploy-parity.sh` 与 `sync-static-manifests.sh`。

### 升级与回滚

升级就是重跑安装那一步：先 `bash deploy/scripts/lib/rendered-cache.sh --ensure`
再 `kubectl apply -f deploy/rendered/<profile>/`。幂等。

回滚（apply 投递）：

```bash
bash deploy/scripts/rollback.sh --to <上一版 rev>              # 只出计划，不碰集群
bash deploy/scripts/rollback.sh --to <上一版 rev> --apply --wait
```

单位是**那一版渲染出来的 `deploy/rendered/<profile>/`**，也就是升级时吃进去的那份
清单：如果那一版提交过渲染产物就直接读那些字节（重渲不会更忠实），没有就用目标 rev
的渲染器二进制现场渲染。它把拓扑送回那一版，不动数据（PVC、库里的行），也不改仓库。
它拒绝往前/旁支的版本（那是变更，走评审），也拒绝渲染出来没有 yaml（apply 空目录会
退出 0，读起来像回滚成功）。默认只打印计划，写集群要显式 `--apply`。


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
sudo cp deploy/systemd/cogneva.service /etc/systemd/system/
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
sed "s/\$USER/$(whoami)/g" deploy/launchd/cogneva.plist > /tmp/cogneva.plist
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
