//! Cogneva 元启动引导器（第二步：Rust 引导器全自动部署）。
//!
//! 职责：
//! 1. 静默探测 CPU/内存/架构/节点；
//! 2. 按环境变量与规模选集群供给：默认装 K3s（单节点 / 多节点 server+agents）；
//!    `COGNEVA_CLUSTER_DISTRO=kubespray` 且资源门禁通过时，用 kubespray 官方
//!    镜像新建标准 Kubernetes（即 K8s），门禁不过则告警并自动回落 K3s。用户
//!    既有集群（K3s 或标准 K8s）只复用、不重建；
//! 3. 生成 intent_config.yaml；
//! 4. 安装容器运行时 / buildah，并按供给装 K3s 或跑 kubespray（或复用现有集群）；
//! 5. 供给运行时镜像：优先下载预构建 release 包（sha256 校验后导入集群），
//!    不可用时回退从源码构建（K3s 单节点本地导入，K3s 多节点与标准 K8s 经
//!    DaemonSet 逐节点分发），再把节点本地 localhost/cogneva:local 播种进集群
//!    内 registry——清单统一 pin localhost:30500/cogneva:local；
//! 6. kubectl apply 部署清单并等待关键 Pod Ready；
//! 7. 打印 WebUI 地址并自动打开浏览器，退出（自毁）。
//!
//! 全程零问答，引导器完全不接触 LLM：接入由部署完成后的 WebUI 强制向导
//! （未配置不可关闭）完成，无人值守自动化直接调向导背后的
//! POST /api/v1/admin/llm-config（先登录拿 admin token）。

use cog_core::declared_wall::Step;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 引导器据以定位仓库根的变量名。三条子命令各读一次，名字写在这里一次：
/// 写两遍时改一处不会报错，另一处会读到一个再没人设置的名字，然后退回 `.`，
/// 读出来的是进程当前目录而不是仓库。
const REPO_ROOT_ENV: &str = "COGNEVA_REPO_ROOT";

/// 等 apiserver 答话的轮询节拍：一拍是一次 `kubectl cluster-info` 加一次
/// `systemctl is-active`。比它更密只是重复读同一份状态。
// cap: fixed — 一拍的代价是两次本地命令；更密只是重复读同一份状态
// keep: 删掉后轮询没有节拍，同一份 kubeconfig 被反复读，白烧 CPU；由「一拍两次本地命令」兜住
const KUBECONFIG_READY_INTERVAL: Duration = Duration::from_secs(2);

/// 等节点 Ready 的轮询节拍：一拍是一次 `kubectl get nodes`。
// cap: fixed — 一拍的代价是一次 kubectl get；更密只是重复读同一份状态
// keep: 删掉后轮询没有节拍，同一份节点状态被反复取，白烧 API；由「一拍一次 kubectl get」兜住
const NODES_READY_INTERVAL: Duration = Duration::from_secs(5);

/// 集群内 registry 播种的一拍：一次 `ctr images push`。
///
/// 它不判结局（结局由推送本身与 registry 进程的状态说），只决定重试的疏密；
/// 失败的推送通常立刻返回，10s 一拍既不会把刚起来的 registry 淹掉，也不会让
/// 一次瞬断把整条装机拖很久。
// cap: fixed — 一拍是一次本地推送；更密只是把同一个失败再问一遍
// keep: 删掉后同一个失败被立刻再问一遍，白占一次推送；由「一拍一次本地推送」兜住
const REGISTRY_SEED_RETRY_INTERVAL: Duration = Duration::from_secs(10);

/// One retry of the site-cache endpoint lookup. The admitter answers a
/// ConfigMap read; a cache the controller is just creating appears within one
/// reconciliation interval.
// cap: fixed — one retry is one ConfigMap read over the overlay; a tighter loop only repeats the same 404
// keep: 删掉后同一个 404 被立刻重问，白占一次 overlay 上的 ConfigMap 读；由「一拍一次端点查询」兜住
const REGISTRY_ENDPOINT_RECHECK_PACE: Duration = Duration::from_secs(10);

/// How long a fresh join waits for its site cache endpoint before leaving
/// `registries.yaml` as it is (the next idempotent join repairs it).
// cap: fixed — covers one controller interval plus the endpoint publish round trip
// keep: 删掉后首台新站会在控制器建好 cache 前就去写镜像地址，留下一个空 endpoint 并要等下一次 join；由「一个控制器周期加发布往返」兜住
const REGISTRY_ENDPOINT_WAIT: Duration = Duration::from_secs(120);

/// 最佳努力的新版本探测单次上限。
///
/// 这一步只提示、绝不阻塞命门链路：3s 之后就当官方没有新版本，静默返回。
// cap: fixed — 这一步只提示、绝不阻塞命门链路：3s 之后就当官方没有新版本，静默返回
// not-a-bound: 这一步只提示、绝不阻塞命门链路：3s 之后就当官方没有新版本，静默返回
// wall: 等=官方版本接口的答复 / 等不到=这一提示整段跳过、静默返回，**绝不阻塞命门链路**——没有版本提示不是装机失败 / 续跑=不适用：这一步只提示
const OUTDATED_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// 在 /var/tmp 下创建 0700 随机工作目录。/var/tmp 全局可写，固定文件名会被
/// symlink 抢跑（root 写文件时被重定向到任意路径），故目录名带 urandom 熵
/// 且用 create_dir 独占创建（已存在即失败，不跟随符号链接）。
fn make_workdir(tag: &str) -> Result<PathBuf> {
    let mut entropy = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .context("无法读取 /dev/urandom")?
        .read_exact(&mut entropy)?;
    let dir = PathBuf::from("/var/tmp").join(format!(
        "cogneva-{tag}-{:016x}",
        u64::from_le_bytes(entropy)
    ));
    std::fs::create_dir(&dir).with_context(|| format!("无法创建工作目录 {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// 把二进制内嵌的部署资产解包到一次性工作目录，并将 COGNEVA_REPO_ROOT 指向它。
/// 预编译引导器没有源码树，但 apply/helm 两条投递路径与密钥初始化都按
/// repo_root()/deploy/... 读盘——解包后这些路径全部可用，磁盘读取逻辑零改动。
fn materialize_assets() -> Result<PathBuf> {
    let dir = make_workdir("assets")?;
    for (rel, data) in embedded_assets::EMBEDDED_ASSETS {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, data)?;
        #[cfg(unix)]
        if rel.ends_with(".sh") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(dir)
}

use anyhow::{bail, Context, Result};
use cog_core::claim_footprint::quantity_bytes;
use cogneva_bootstrap::{admitter, cli, discovery, Distro};
use download::{curl_to_file, curl_to_string, pick_alive, probe as probe_alive, LARGE, MANDATORY};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tracing::{info, warn};

mod apt;
mod download;
mod kubespray;
mod privileges;
mod render_delivery;

/// 构建期内嵌的部署资产（预渲染清单 / init-secrets 脚本 / helm chart），
/// 由 build.rs 从 deploy/ 打包生成。
mod embedded_assets {
    include!(concat!(env!("OUT_DIR"), "/bootstrap_assets.rs"));
}

/// 集群供给决策：发行版 + 是否多节点 +（若有）从 kubespray 回落 K3s 的原因。
#[derive(Debug, Clone)]
struct ProvisionDecision {
    distro: Distro,
    multi: bool,
    fallback_reason: Option<String>,
}

/// 读取 `COGNEVA_CLUSTER_DISTRO=k3s|kubespray`（默认 k3s）。非法值告警回落 k3s。
fn requested_distro() -> Distro {
    match std::env::var("COGNEVA_CLUSTER_DISTRO")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("kubespray") => Distro::Kubespray,
        Some("k3s") | None => Distro::K3s,
        Some(other) => {
            warn!("未知 COGNEVA_CLUSTER_DISTRO={other}，按默认 k3s 处理");
            Distro::K3s
        }
    }
}

/// 决定集群供给：用户选 kubespray 时先过资源门禁（本机控制面内存 ≥2GB；多节点
/// 要求工作节点 SSH 免密可达），不过则告警并**自动回落 K3s**，元启动不中断。
/// K3s 路径维持现状（内存 <2GB 或单节点 → 单节点，否则多节点）。
async fn decide_provision(hw: &Hardware) -> ProvisionDecision {
    let k3s_multi = hw.mem_total_mb >= 2048 && hw.nodes > 1;
    let fallback = |reason: String| {
        warn!("{reason}：自动回落 K3s 供给");
        ProvisionDecision {
            distro: Distro::K3s,
            multi: k3s_multi,
            fallback_reason: Some(reason),
        }
    };

    match requested_distro() {
        Distro::K3s => ProvisionDecision {
            distro: Distro::K3s,
            multi: k3s_multi,
            fallback_reason: None,
        },
        Distro::Kubespray => {
            if hw.mem_total_mb < 2048 {
                return fallback(format!(
                    "kubespray 标准 K8s 控制面需要 ≥2GB 内存，当前 {}MB",
                    hw.mem_total_mb
                ));
            }
            info!("资源门禁通过：使用 kubespray 新建标准 Kubernetes");
            ProvisionDecision {
                distro: Distro::Kubespray,
                multi: false,
                fallback_reason: None,
            }
        }
    }
}

/// 部署 profile：Helm chart 预渲染产物的环境形态。chart 是拓扑唯一权威源，
/// 环境差异（containerd socket、StorageClass、git-remote 供给方式）在 CI
/// 渲染时固化进各 profile，元启动探测环境后选定，用户不做选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Profile {
    /// K3s 单节点：/run/k3s/containerd、local-path + Retain SC、git-remote 走宿主 hostPath。
    K3sSingle,
    /// K3s 多节点：同上，但 git-remote 走集群卷（hostPath 跨节点不可达）。
    K3sMulti,
    /// 标准 K8s（kubeadm/EKS 等）：标准 containerd socket、PVC 跟随集群默认 SC。
    K8sStandard,
}

impl Profile {
    /// 渲染目录名。名字本身声明在 `lib.rs`：计划里的部署分支序列化成同一个字面
    /// 量，两处各写一遍时改一处不报错，另一处会指向一个没人产出过的目录。
    fn dir_name(self) -> &'static str {
        match self {
            Profile::K3sSingle => cogneva_bootstrap::PROFILE_K3S_SINGLE,
            Profile::K3sMulti => cogneva_bootstrap::PROFILE_K3S_MULTI,
            Profile::K8sStandard => cogneva_bootstrap::PROFILE_K8S_STANDARD,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct Hardware {
    cpu_cores: usize,
    mem_total_mb: u64,
    arch: String,
    nodes: usize,
    /// /dev/kvm 可用：可启用 Firecracker 微虚拟机沙盒（审计 2.5.4）。
    kvm: bool,
}

#[derive(Debug, Serialize)]
struct IntentConfig {
    /// 实际供给的发行版（k3s / kubespray）；资源门禁回落时记的是回落结果。
    distro: Distro,
    /// 是否多节点形态（决定 K3s server+agents 与应用副本/事件总线）。
    multi: bool,
    /// 请求 kubespray 但门禁不过、自动回落 K3s 时的原因。
    fallback_reason: Option<String>,
    hardware: Hardware,
}

/// 节点数探测：env COGNEVA_NODES 显式覆盖优先；否则读集群自己的 node 列表。
///
/// 没有集群时是 1——一台刚装好的机器就是它自己的全部，别的节点会自己加入。
/// 这里没有、也不该有第二份节点清单：`kubectl get nodes` 是唯一事实源。
async fn probe_nodes() -> usize {
    if let Ok(v) = std::env::var("COGNEVA_NODES") {
        if let Ok(n) = v.parse::<usize>() {
            if n >= 1 {
                return n;
            }
        }
        warn!("COGNEVA_NODES={v} 无法解析为正整数，按实际探测");
    }
    let out = Command::new("kubectl")
        .args(["get", "nodes", "-o", "name"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    if let Ok(o) = out {
        if o.status.success() {
            let n = String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count();
            if n >= 1 {
                return n;
            }
        }
    }
    1
}

/// Ready server-site nodes: the measured input every stateful replica count is
/// derived from. The count itself lives in `deploy/scripts/ready-servers.sh` —
/// the render chain reads the same script, so the definition exists once. This
/// side only runs it and parses the number: an unreadable answer is 0, and the
/// multi-site chart refuses 0, so a delivery holds instead of shrinking
/// NATS/Qdrant to one replica.
async fn probe_ready_servers() -> usize {
    let script = repo_root().join("deploy/scripts/ready-servers.sh");
    let out = Command::new("bash")
        .arg(&script)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<usize>()
            .unwrap_or(0),
        _ => 0,
    }
}

/// The host's total memory in MiB, or 0 when `/proc/meminfo` cannot be read.
///
/// Read from the kernel rather than from any config the installer wrote: this
/// number sizes reservations and watermarks for exactly what is on the machine
/// now, and a file on the disk says what was meant, not what is there.
fn host_mem_total_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| cogneva_bootstrap::mem_total_kb(&s))
        .map(|kb| kb / 1024)
        .unwrap_or(0)
}

async fn probe_hardware() -> Hardware {
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mem_total_mb = host_mem_total_mb();
    Hardware {
        cpu_cores,
        mem_total_mb,
        arch: std::env::consts::ARCH.to_string(),
        nodes: probe_nodes().await,
        kvm: Path::new(KVM_DEVICE).exists(),
    }
}

async fn run(cmd: &str, args: &[&str]) -> Result<()> {
    let status = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .status()
        .await
        .with_context(|| format!("无法执行 {cmd}"))?;
    if !status.success() {
        bail!("{cmd} {:?} 退出码 {:?}", args, status.code());
    }
    Ok(())
}

/// 与 `run` 相同，但把子进程自己的话（stdout / stderr）收进错误里，同时照原样
/// 打到控制台。
///
/// `run` 的错误里只有命令行和退出码；一条失败的原因常常只写在那条命令自己的
/// 输出里（helm 说 release Secret 超限、kubectl 说字段冲突），收进来的那一句
/// 才是上层能据以判"这是不是换条路就装得下的失败"的证据。
async fn run_capturing_output(cmd: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("无法执行 {cmd}"))?;
    print!("{}", String::from_utf8_lossy(&out.stdout));
    eprint!("{}", String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        bail!(
            "{cmd} {:?} 退出码 {:?}：{}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// `run`, with a set of environment variables for that child only. The caller's
/// environment is the installer's; a sub-script that has to agree with the
/// manifests gets told what they say instead of inheriting a default.
async fn run_with_env(cmd: &str, args: &[&str], envs: &[(&str, &str)]) -> Result<()> {
    let status = Command::new(cmd)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .status()
        .await
        .with_context(|| format!("无法执行 {cmd}"))?;
    if !status.success() {
        bail!("{cmd} {:?} 退出码 {:?}", args, status.code());
    }
    Ok(())
}

/// `run` with a document on stdin: `kubectl apply -f -` reads its objects from
/// the pipe, so nothing is written to a temporary file whose lifetime or path
/// could become the thing that is wrong.
async fn run_with_stdin(cmd: &str, args: &[&str], input: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .with_context(|| format!("无法执行 {cmd}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .await
            .with_context(|| format!("无法把清单写给 {cmd}"))?;
    }
    let status = child.wait().await?;
    if !status.success() {
        bail!("{cmd} {:?} 退出码 {:?}", args, status.code());
    }
    Ok(())
}

async fn command_exists(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 复用现有集群（kubectl 可用且能连通）则跳过安装。
async fn cluster_ready() -> bool {
    Command::new("kubectl")
        .args(["cluster-info"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// K3s 安装脚本地址：受限网络下 get.k3s.io 背后的 GitHub releases 必挂，
/// 走 rancher 国内镜像站。
const K3S_INSTALL_SH_CN: &str = "https://rancher-mirror.rancher.cn/k3s/k3s-install.sh";
const K3S_INSTALL_SH_INTL: &str = "https://get.k3s.io";

/// 下载 K3s 安装脚本到本地（带总超时）后执行。
///
/// 不用 `curl ... | sh -`：管道左侧的失败在 POSIX sh 里看不见（没有 pipefail 时
/// 退出码取的是右侧），curl 超时会被表现成 sh 的语法错误或"脚本里什么都没做"，
/// 报错指向完全无关的地方。先落盘再执行，失败点才落在真正失败的那一步。
async fn run_k3s_install_script(cn_mirror: bool, env: &str) -> Result<()> {
    let url = if cn_mirror {
        K3S_INSTALL_SH_CN
    } else {
        K3S_INSTALL_SH_INTL
    };
    let dir = make_workdir("k3s-install")?;
    let script_path = dir.join("k3s-install.sh");
    curl_to_file(url, &script_path, MANDATORY)
        .await
        .with_context(|| format!("下载 K3s 安装脚本失败: {url}"))?;
    let script = script_path.to_string_lossy().into_owned();
    // OpenCloudOS ships a `/usr/share/selinux` directory even when SELinux is
    // disabled, so the official installer still tries to pull k3s-selinux and
    // then fails on a container-selinux version its repos do not carry. Skipping
    // the policy RPM is the correct choice when the kernel has no SELinux state
    // to enforce; leaving it unset would fail the node before K3s starts.
    let env = k3s_install_environment(env, selinux_disabled());
    let cmd = if env.is_empty() {
        format!("sh '{script}'")
    } else {
        format!("{env} sh '{script}'")
    };
    let mut child = Command::new("sh");
    child.arg("-c").arg(&cmd);
    if !env.is_empty() {
        // 环境前缀已写进命令行，这里只是把同一份环境给 sh 本身，
        // 让安装脚本内的子进程继承（K3S_URL/K3S_TOKEN 走子进程读取）
        for kv in env.split_whitespace() {
            if let Some((k, v)) = kv.split_once('=') {
                child.env(k, v);
            }
        }
    }
    let status = child.status().await?;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    if !status.success() {
        bail!("K3s 安装脚本退出码 {:?}", status.code());
    }
    Ok(())
}

/// Whether this kernel exposes no SELinux enforcement state at all. A missing
/// `/sys/fs/selinux/enforce` is "disabled" (or no SELinux), not a reading that
/// should be guessed from a distro name.
fn selinux_disabled() -> bool {
    !Path::new("/sys/fs/selinux/enforce").exists()
}

/// Add the installer's skip switch only when SELinux is actually disabled. A
/// host with SELinux enforcing must keep the policy package requirement.
fn k3s_install_environment(env: &str, skip_selinux_rpm: bool) -> String {
    if skip_selinux_rpm {
        format!("INSTALL_K3S_SKIP_SELINUX_RPM=true {env}")
    } else {
        env.to_string()
    }
}

/// The environment prefix handed to the installer on a *join*. Joining runs
/// the same script as the server install, so it needs the same SELinux/skip
/// switch; the CN mirror switch is orthogonal and must stay outermost so the
/// installer's own URL selection sees it.
fn k3s_join_install_environment(cn_mirror: bool, env: &str, skip_selinux_rpm: bool) -> String {
    let env = k3s_install_environment(env, skip_selinux_rpm);
    if cn_mirror {
        format!("INSTALL_K3S_MIRROR=cn {env}")
    } else {
        env
    }
}

/// K3s reads both the server's and an agent's settings from this file; it must
/// exist before the first start of the service.
const K3S_CONFIG_PATH: &str = "/etc/rancher/k3s/config.yaml";

/// The mirror file K3s reads at start. Production is under `/etc/rancher`;
/// the rejoin harness points it at a temporary file so a second join can be
/// exercised without root and without touching the host's real mirrors.
const K3S_REGISTRIES_PATH: &str = "/etc/rancher/k3s/registries.yaml";

/// The directory K3s hands the kubelet as its config directory. Kubelet merges
/// the `.conf` files in it in lexical order, later ones winning, on top of its
/// own defaults and on top of K3s's generated `00-k3s-defaults.conf`. That is
/// why the name below sorts after that one, and before the `10-cli-config.conf`
/// K3s copies an operator's `--config` file to: this bound may overrule K3s's
/// default, never the operator's own setting.
const K3S_KUBELET_DROPIN_DIR: &str = "/var/lib/rancher/k3s/agent/etc/kubelet.conf.d";

/// Write the node's memory QoS settings where K3s will read them.
///
/// Never overwrites: a config file on the node is an operator's decision, and
/// this one file holds every kubelet argument -- taking it over would silently
/// discard whatever else is in it. The reservation and the eviction threshold
/// are derived from this node's own readings, so the same code produces the
/// right numbers on a small node and a large one.
fn write_k3s_qos_config(mem_total_mb: u64, cpu_cores: usize) -> Result<()> {
    let path = Path::new(K3S_CONFIG_PATH);
    if path.exists() {
        warn!(
            "{K3S_CONFIG_PATH} 已存在，保留不覆盖：请自行确认其中含节点内存预留与 \
             memory.available 驱逐阈值（本次未按 {mem_total_mb}MiB / {cpu_cores} 核推导的值写入）"
        );
        return Ok(());
    }
    std::fs::create_dir_all("/etc/rancher/k3s")?;
    let qos = cogneva_bootstrap::node_qos(mem_total_mb, cpu_cores as u32);
    std::fs::write(path, cogneva_bootstrap::k3s_qos_config_yaml(&qos))?;
    info!(
        "已预置节点内存 QoS（非 Pod 预留 cpu={}m / memory={}MiB，memory.available<{}MiB 触发驱逐）→ {K3S_CONFIG_PATH}",
        qos.reserved_cpu_milli, qos.reserved_memory_mb, qos.eviction_memory_mb
    );
    Ok(())
}

/// Write the drop-in that bounds the image store by age.
///
/// Not a kubelet argument, and it cannot be one: `imageMaximumGCAge` has no
/// kubelet flag, so a `kubelet-arg` naming it stops the kubelet and the node
/// never comes up. It has to be written before the first start, like the config
/// file above, because the K3s agent only creates the directory at its own
/// start and the kubelet reads the whole directory once. Same policy on an
/// existing file: it is the operator's if they put one there.
fn write_k3s_kubelet_image_gc_dropin() -> Result<()> {
    let dir = Path::new(K3S_KUBELET_DROPIN_DIR);
    let path = dir.join(cogneva_bootstrap::K3S_IMAGE_GC_DROPIN_FILE);
    if path.exists() {
        warn!(
            "{} 已存在，保留不覆盖：请自行确认其中含 imageMaximumGCAge",
            path.display()
        );
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(&path, cogneva_bootstrap::k3s_kubelet_image_gc_dropin_yaml())?;
    info!(
        "已预置镜像按年龄回收（{} 未使用的镜像可被回收）→ {}",
        cogneva_bootstrap::IMAGE_GC_MAX_AGE,
        path.display()
    );
    Ok(())
}

/// An environment variable that carries nothing is not carrying a value.
fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// The device's sustained write throughput and the reading it came from, as an
/// operator who measured them hands them over, or `None` when they handed over
/// none.
///
/// Read here rather than measured here on purpose. The install host is idle, so
/// a measurement taken on it reads the device's cache burst, not the rate it
/// settles at under load -- and it is the settled rate the watermarks are sized
/// from, so a burst reading would size them several times too large. The
/// measurement is taken while the device is working, which is a moment the
/// installer is not at, so it arrives as an input.
///
/// `None` is not a failure: a node installed without a measurement keeps the
/// kernel's own watermarks, which is the honest state for a number nobody took.
/// The whole reading is required, not just the rate: the drop-in records where
/// the number came from, and a header missing a field reads as if the reading
/// never had it.
fn node_io_reading_input() -> Option<(u64, cogneva_bootstrap::ThroughputReading)> {
    let raw = nonempty_env("COGNEVA_NODE_IO_WRITE_BYTES_PER_SEC")?;
    let sustained = raw.trim().parse::<u64>().ok();
    let device = nonempty_env("COGNEVA_NODE_IO_DEVICE");
    let window = nonempty_env("COGNEVA_NODE_IO_WINDOW");
    let busy =
        nonempty_env("COGNEVA_NODE_IO_BUSY_PERCENT").and_then(|b| b.trim().parse::<u8>().ok());
    let measured_at = nonempty_env("COGNEVA_NODE_IO_MEASURED_AT");
    if let (Some(sustained), Some(device), Some(window), Some(busy), Some(measured_at)) =
        (sustained, device, window, busy, measured_at)
    {
        return Some((
            sustained,
            cogneva_bootstrap::ThroughputReading {
                device,
                window,
                busy_percent: busy,
                measured_at,
            },
        ));
    }
    warn!(
        "宿主脏页水位本次不写：COGNEVA_NODE_IO_WRITE_BYTES_PER_SEC 已设，但读数来源不齐\
         （需连同 COGNEVA_NODE_IO_DEVICE / _WINDOW / _BUSY_PERCENT / _MEASURED_AT 一起给）。\
         水位要记下它读自哪张盘、哪个窗口、同窗多忙、何时量的，缺一项就等于让头注释谎称读数没有那一项"
    );
    None
}

/// Write the drop-in that carries this node's writeback watermarks, or report
/// how the one already on the node disagrees with what this reading derives.
///
/// Same policy as the config files above on a file that exists -- it is the
/// operator's decision -- but with a read-back, because a file that is never
/// overwritten otherwise has nothing that can say the node is running watermarks
/// this derivation would not produce, or that a hand-written file has drifted
/// from it. The comparison is over the settings rather than the bytes: the
/// header records the reading and moves on every re-measurement even when the
/// watermarks do not.
///
/// Applying is a separate step, and the hop between the rule that watches these
/// watermarks and this write is a person: the reading comes from a rule firing
/// on a working device and an operator carrying it here, not from any loop.
async fn write_node_io_sysctl_dropin(
    disk: &cogneva_bootstrap::NodeDiskIo,
    reading: &cogneva_bootstrap::ThroughputReading,
) -> Result<()> {
    let path = Path::new(cogneva_bootstrap::NODE_IO_SYSCTL_FILE);
    let derived = cogneva_bootstrap::sysctl_node_io_conf(disk, reading);
    if path.exists() {
        let on_node = std::fs::read_to_string(path)?;
        let disagreements = cogneva_bootstrap::sysctl_conf_disagreements(&on_node, &derived);
        if disagreements.is_empty() {
            info!("{} 与本次推导一致，保留不覆盖", path.display());
        } else {
            warn!(
                "{} 已存在且与本次推导不一致（保留不覆盖）：{}。\
                 请自行确认盘上这份是操作者的决定，还是按旧设备／旧口径留下的过期值",
                path.display(),
                disagreements.join("；")
            );
        }
        return Ok(());
    }
    std::fs::create_dir_all("/etc/sysctl.d")?;
    std::fs::write(path, &derived)?;
    let status = Command::new("sysctl").arg("--system").status().await?;
    if !status.success() {
        warn!(
            "sysctl --system 退出码 {:?}：{} 已写入，但水未必即刻生效",
            status.code(),
            path.display()
        );
    }
    info!(
        "已按设备稳态写 {}/s 预置脏页水位（dirty_background_bytes={} / dirty_bytes={}）→ {}",
        disk.sustained_write_bytes_per_sec,
        disk.dirty_background_bytes,
        disk.dirty_bytes,
        path.display()
    );
    Ok(())
}

/// Is a local systemd unit active right now? Missing systemd (or a unit that
/// does not exist) is "not active", not an error: the caller only uses this to
/// choose a path.
async fn unit_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

/// The single entry's onboarding decision: a machine that is not already a
/// server and can see an existing cluster joins it as an agent instead of
/// provisioning a second control plane.
///
/// A machine that already runs a server keeps the install path (probe, reuse or
/// upgrade). A machine with nothing in sight installs greenfield. Discovery is
/// bounded by its own per-rung windows, so a site with no cluster pays a few
/// seconds before the install starts, not a hang.
async fn join_if_discovered() -> Result<bool> {
    if unit_active("k3s").await {
        return Ok(false);
    }
    match discovery::discover_server().await {
        Ok(found) => {
            info!(
                "发现已有集群 {}（来源：{}）：以 agent 身份加入，不再新建控制面",
                found.server,
                found.source.as_str()
            );
            join_cluster().await?;
            Ok(true)
        }
        Err(e) => on_discovery_error(e, discovery::overlay_peer_present().await).await,
    }
}

/// An overlay with peers but no reachable server is a candidate that lost the
/// discovery race, not a blank site. Greenfielding here would start a second
/// control plane on a machine that is already meant to join one. The join unit
/// retries the same idempotent command; a site with no peers is still allowed
/// to become the first server.
async fn on_discovery_error(e: anyhow::Error, peers_present: bool) -> Result<bool> {
    if peers_present {
        info!("overlay 有 peer 但没有可达 server（{e}）：按候选节点重试 join，不新建控制面");
        install_join_agent_unit().await?;
        Ok(true)
    } else {
        info!("未发现已有集群，按新集群安装（{e}）");
        Ok(false)
    }
}

/// Path of the long-running admission unit installed on server nodes.
const ADMITTER_UNIT_PATH: &str = "/etc/systemd/system/cogneva-admitter.service";

/// Path of the node-side unit that retries the idempotent join until this host
/// has become a cluster member. It is the trigger the one-shot command lacks:
/// cloud-init can run before the overlay is reachable, and a host whose first
/// boot is already over would otherwise stay a candidate forever.
const JOIN_AGENT_UNIT_PATH: &str = "/etc/systemd/system/cogneva-join-agent.service";

/// The binary the unit runs. The bootstrap may run from a temporary download
/// that is gone after the install, so the unit needs its own copy.
const ADMITTER_BIN_PATH: &str = "/usr/local/bin/cogneva-bootstrap";

/// The unit body is kept as a pure function so its contract can be tested
/// without writing to `/etc`. The service retries only failures: a successful
/// join exits, and the next boot runs the same idempotent command again.
fn join_agent_unit(cn_mirror: bool) -> String {
    let environment = if cn_mirror {
        "Environment=\"COGNEVA_BOOTSTRAP_NONINTERACTIVE=1\"\n\
         Environment=\"COGNEVA_CN_MIRROR=1\"\n"
    } else {
        "Environment=\"COGNEVA_BOOTSTRAP_NONINTERACTIVE=1\"\n"
    };
    format!(
        "[Unit]\n\
         Description=Cogneva zero-touch join (this node runs its own agent join)\n\
         After=network-online.target easytier.service\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         {environment}\
         ExecStart=/usr/local/bin/cogneva-bootstrap join\n\
         Restart=on-failure\n\
         RestartSec=30\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    )
}

/// Install or refresh the node-side join trigger.
///
/// This deliberately refuses a host that already runs a K3s server: `join`
/// would try to add that server to itself as an agent. The candidate side is
/// the intended caller, and the join it starts remains the same idempotent
/// path (same discovery ladder and same admitter token).
/// 引导器落地的两个路径。生产是固定的 /etc 与 /usr/local/bin；单测把落点指到
/// 临时目录（环境变量只在测试里出现），于是"写单元、调 systemctl"这条路径能在
/// 不需要 root 的机器上整段跑一遍。
fn join_agent_unit_path() -> PathBuf {
    std::env::var("COGNEVA_JOIN_AGENT_UNIT_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(JOIN_AGENT_UNIT_PATH))
}

/// The k3s agent config the join writes. Production is `/etc/rancher/k3s/
/// config.yaml`; the no-op harness points it at a temporary directory so it can
/// assert the already-joined path writes nothing.
fn k3s_config_path() -> PathBuf {
    std::env::var("COGNEVA_K3S_CONFIG_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(K3S_CONFIG_PATH))
}

/// The registry mirror file the join refreshes. Production is `/etc/rancher/
/// k3s/registries.yaml`; the no-op harness points it at a temporary file.
fn k3s_registries_path() -> PathBuf {
    std::env::var("COGNEVA_K3S_REGISTRIES_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(K3S_REGISTRIES_PATH))
}

fn bootstrap_bin_path() -> PathBuf {
    std::env::var("COGNEVA_BOOTSTRAP_BIN_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(ADMITTER_BIN_PATH))
}

async fn install_join_agent_unit() -> Result<()> {
    if unit_active("k3s").await {
        bail!("这台机器已运行 K3s server；join-agent 只装在候选 agent 节点上");
    }
    let exe = std::env::current_exe().context("读不到引导器自身路径")?;
    let bin = bootstrap_bin_path();
    if exe.as_path() != bin.as_path() {
        std::fs::copy(&exe, &bin)
            .with_context(|| format!("复制引导器到 {} 失败", bin.display()))?;
    }
    let unit_path = join_agent_unit_path();
    std::fs::write(&unit_path, join_agent_unit(cn_mirror()))
        .with_context(|| format!("写 {} 失败", unit_path.display()))?;
    run("systemctl", &["daemon-reload"]).await?;
    run("systemctl", &["enable", "cogneva-join-agent.service"]).await?;
    run("systemctl", &["restart", "cogneva-join-agent.service"]).await?;
    info!(
        "节点侧自动入群单元已启用；join 失败会按 RestartSec 重试，成功后单元退出，重启再幂等检查"
    );
    Ok(())
}

/// Install or refresh the cluster-side admission unit on this server node.
///
/// Only servers carry the node token the admittter hands out, so agents skip
/// this. The advertised address is the node's InternalIP as the apiserver
/// reports it -- the address a new node should use -- not a guess from the
/// interface list.
async fn install_admitter_unit() -> Result<()> {
    if !unit_active("k3s").await {
        return Ok(());
    }
    let exe = std::env::current_exe().context("读不到引导器自身路径")?;
    std::fs::copy(&exe, ADMITTER_BIN_PATH)
        .with_context(|| format!("复制引导器到 {ADMITTER_BIN_PATH} 失败"))?;
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_string();
    let out = Command::new("kubectl")
        .args([
            "get",
            "node",
            &host,
            "-o",
            "jsonpath={.status.addresses[?(@.type==\"InternalIP\")].address}",
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .context("读本节点 InternalIP 失败")?;
    let ip = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || ip.is_empty() {
        bail!("读不到本节点的 InternalIP（kubectl 未返回地址）");
    }
    let server = format!("https://{ip}:6443");
    std::fs::write(
        ADMITTER_UNIT_PATH,
        admitter::systemd_unit(&server, "easytier-cli peer"),
    )
    .with_context(|| format!("写 {ADMITTER_UNIT_PATH} 失败"))?;
    run("systemctl", &["daemon-reload"]).await?;
    run("systemctl", &["enable", "cogneva-admitter.service"]).await?;
    run("systemctl", &["restart", "cogneva-admitter.service"]).await?;
    // Label the node so monitoring finds this admitter without a machine list:
    // the scrape job keeps nodes carrying this label and rewrites the address to
    // their InternalIP on the admitter's port. Best-effort -- an install is not
    // failed because the metrics face could not be pointed at it.
    match Command::new("kubectl")
        .args([
            "label",
            "node",
            &host,
            "cogneva.io/admitter=true",
            "--overwrite",
        ])
        .stdin(Stdio::null())
        .output()
        .await
    {
        Ok(out) if out.status.success() => {}
        Ok(out) => warn!(
            "admitter 单元已起，但节点标签未写上：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
        Err(err) => warn!("admitter 单元已起，但 kubectl label 跑不起来：{err}"),
    }
    info!("admitter 常驻单元已启用（新节点使用 {server}）");
    Ok(())
}

/// Let the declaration of a directory-backed claim grow.
///
/// K3s creates its default `local-path` class without online expansion. A claim
/// on it can therefore never have its request raised, and the volume-capacity
/// loop -- which learns the shortfall from `cogneva_data_volume_used_bytes` --
/// has no way to say it: the API refuses the patch. Turning the flag on opens
/// that path; the growth itself is the host grower's job, which extends the LV
/// under the mount to the size the declaration now names.
///
/// Best-effort: a cluster without this class (standard Kubernetes, or a K3s
/// whose default class was renamed) has its own storage decision, and a warning
/// names what could not be turned on rather than failing an install over it.
async fn ensure_default_local_class_expands() {
    // K3s's packaged class name; not a topology fact we are choosing.
    const CLASS: &str = "local-path";
    let out = Command::new("kubectl")
        .args([
            "patch",
            "storageclass",
            CLASS,
            "--type=merge",
            "-p",
            "{\"allowVolumeExpansion\":true}",
        ])
        .stdin(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => info!(class = CLASS, "默认本地存储类已允许在线扩容"),
        Ok(o) => warn!(
            class = CLASS,
            error = %String::from_utf8_lossy(&o.stderr).trim(),
            "默认本地存储类不能在线扩容：声明无法从用量抬高，卷只能停在当前大小"
        ),
        Err(e) => warn!(class = CLASS, error = %e, "无法执行 kubectl patch storageclass"),
    }
}

/// Record the placement facts discovery used to place this node.
///
/// Three annotations, each a reading: `cogneva.site` is the role the node holds
/// (control-plane nodes are servers, the rest are workers), `cogneva.io/iface`
/// is the local interface that carries the address the apiserver registered,
/// and `cogneva.io/subnet` is that address's own network. Nothing here is a
/// declaration -- a node with several interfaces registers exactly one of them,
/// and this names the same one from the machine's own table rather than a list
/// somebody kept.
///
/// `cogneva.site` is also written as a **label**. The annotation is the
/// discovery record; placement reads labels (`nodeSelector`, the site topology
/// spread, and the capacity vector's `metadata.labels`). A node with only the
/// annotation has joined and is still invisible to every site rule.
///
/// Best-effort on purpose: a node that has just joined may need a moment before
/// its kubeconfig answers, and a missing annotation is a reading that has not
/// landed yet, not a reason to fail the join.
async fn annotate_this_node() {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .to_string();
    if host.is_empty() {
        warn!("读不到主机名，跳过站点注解");
        return;
    }
    let jsonpath =
        "jsonpath={.status.addresses[?(@.type==\"InternalIP\")].address}{\"\\n\"}{.metadata.labels.node-role\\.kubernetes\\.io/control-plane}";
    let out = Command::new("kubectl")
        .args(["get", "node", &host, "-o", jsonpath])
        .env("KUBECONFIG", K3S_KUBECONFIG)
        .stdin(Stdio::null())
        .output()
        .await;
    let Ok(out) = out else {
        warn!("kubectl 不可用，跳过站点注解");
        return;
    };
    if !out.status.success() {
        warn!("读不到本节点的地址/角色，跳过站点注解");
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let ip = lines.next().unwrap_or("").trim();
    let control_plane = lines.next().unwrap_or("").trim() == "true";
    if ip.is_empty() {
        warn!("本节点没有 InternalIP，跳过站点注解");
        return;
    }
    let out = Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .stdin(Stdio::null())
        .output()
        .await;
    let Ok(out) = out else {
        warn!("读不到本机接口表，跳过站点注解");
        return;
    };
    let interfaces =
        cogneva_bootstrap::parse_ipv4_interfaces(&String::from_utf8_lossy(&out.stdout));
    let Some((site, iface, subnet)) =
        cogneva_bootstrap::node_placement_annotations(&interfaces, ip, control_plane)
    else {
        warn!(ip, "本机接口表里没有这个地址，跳过站点注解");
        return;
    };
    let site_label = cogneva_bootstrap::node_site_label(&site);
    let out = Command::new("kubectl")
        .args([
            "annotate",
            "node",
            &host,
            "--overwrite",
            &site_label,
            &format!("cogneva.io/iface={iface}"),
            &format!("cogneva.io/subnet={subnet}"),
        ])
        .env("KUBECONFIG", K3S_KUBECONFIG)
        .stdin(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => info!(
            site,
            iface, subnet, "站点注解已写入（site/iface/subnet 来自本机读数）"
        ),
        Ok(o) => warn!(
            error = %String::from_utf8_lossy(&o.stderr).trim(),
            "站点注解写入失败"
        ),
        Err(e) => warn!(error = %e, "站点注解写入失败"),
    }

    // The label is the scheduling face of the same fact. Best-effort like the
    // annotation: failing to write it must not fail a join that already
    // succeeded, but the warning names the consequence -- site placement will
    // not see this node.
    let out = Command::new("kubectl")
        .args(["label", "node", &host, "--overwrite", &site_label])
        .env("KUBECONFIG", K3S_KUBECONFIG)
        .stdin(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            info!(
                site,
                "站点标签已写入（nodeSelector/topology/capacity vector 按 label 读）"
            )
        }
        Ok(o) => warn!(
            error = %String::from_utf8_lossy(&o.stderr).trim(),
            "站点标签写入失败：该节点不会进入站点放置"
        ),
        Err(e) => warn!(error = %e, "kubectl 不可用，跳过站点标签"),
    }
}

fn write_registry_mirror(host: &str, endpoint: &str) {
    let path = k3s_registries_path();
    // An absent file is the ordinary no-mirrors case (the CN-mirror block above
    // only writes one when that path is in play); any other read error is a fact
    // the operator has to see, not a reason to pretend the file was empty and
    // overwrite whatever it holds.
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(error) => {
            warn!(
                path = %path.display(),
                %error,
                "registries.yaml 读不出来，未改；镜像仍走原 host"
            );
            None
        }
    };
    let Some(existing) = existing else { return };
    let Some(mut merged) = cogneva_bootstrap::merge_registry_mirror(&existing, host, endpoint)
    else {
        warn!(
            path = %path.display(),
            "registries.yaml 读不懂，未改；镜像仍走原 host（不是覆盖一份看不见的清单）"
        );
        return;
    };
    // The cache walker names the writer NodePort as 127.0.0.1:<port>. containerd
    // treats that as HTTPS unless it has an explicit HTTP endpoint, unlike
    // localhost. Point it at this node's writer NodePort; the site mirror above
    // still points workload images at the local cache.
    let node_ip = discovery::overlay_identity()
        .map(|(_, address)| address)
        .unwrap_or_else(|| "127.0.0.1".to_string());
    if let Some((walker_host, walker_endpoint)) = cogneva_bootstrap::walker_mirror(host, &node_ip) {
        let Some(with_walker) =
            cogneva_bootstrap::merge_registry_mirror(&merged, &walker_host, &walker_endpoint)
        else {
            warn!(
                path = %path.display(),
                "registries.yaml 读不懂走查边车的 host，未改；镜像仍走原 host"
            );
            return;
        };
        merged = with_walker;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if merged == existing {
        info!(
            host,
            endpoint,
            path = %path.display(),
            "registries.yaml 已是本站缓存，未改写"
        );
        return;
    }
    match std::fs::write(&path, merged) {
        Ok(()) => info!(host, endpoint, path = %path.display(), "registries.yaml 已指向本站缓存"),
        Err(error) => {
            warn!(path = %path.display(), %error, "registries.yaml 写入失败；镜像仍走原 host")
        }
    }
}

/// Resolve this machine's site cache from the cluster's endpoint table.
///
/// The explicit env pair wins: an installer that already knows the NodePort does
/// not need a round trip. Otherwise the node asks the admitter by its physical
/// site. On a fresh join the label that makes the controller create the cache is
/// written by `report_placement`, so the caller can wait one controller interval
/// for the endpoint to appear.
async fn refresh_registry_mirror(server: &str, wait: Duration) {
    let explicit = (
        std::env::var("COGNEVA_REGISTRY_MIRROR_HOST").ok(),
        std::env::var("COGNEVA_REGISTRY_MIRROR_ENDPOINT").ok(),
    );
    if let (Some(host), Some(endpoint)) = explicit {
        if !host.trim().is_empty() && !endpoint.trim().is_empty() {
            write_registry_mirror(host.trim(), endpoint.trim());
            return;
        }
    }
    let Some((role, _, _)) = discovery::local_placement() else {
        warn!("算不出本机站点，未刷新 registries.yaml 的镜像 mirror");
        return;
    };
    let Some(physical) = physical_site_for_join(&role).await else {
        warn!("读不到 EasyTier peer 名，未刷新 registries.yaml 的镜像 mirror");
        return;
    };
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        if let Some((host, endpoint)) = discovery::registry_endpoint(server, &physical).await {
            write_registry_mirror(&host, &endpoint);
            return;
        }
        if tokio::time::Instant::now() >= deadline {
            info!(
                physical,
                "本站 cache 端点尚未发布；registries.yaml 保持原状，下次 join 再刷新"
            );
            return;
        }
        tokio::time::sleep(REGISTRY_ENDPOINT_RECHECK_PACE).await;
    }
}

/// The `join` subcommand: add this machine to an existing K3s server as an
/// agent.
///
/// The node runs this itself (cloud-init or first boot) and needs no cluster
/// credentials beforehand: the server is discovered through the fixed ladder
/// (`COGNEVA_JOIN_SERVER` → this machine's existing config → LAN broadcast →
/// easytier peer list → magic DNS → rendezvous), and the token comes from a
/// token file or the admitter, asked at the discovered server and then at the
/// other peers when that server does not host it. The node registers under the
/// same name the overlay knows (`K3S_NODE_NAME`), and the agent version is read
/// from the server's `/version`. `COGNEVA_NODE_IP` /
/// `COGNEVA_FLANNEL_IFACE` still carry the network this node was declared with;
/// without them a node with several interfaces joins with whichever address the
/// installer picks, and every later change of that address drags the node's
/// registration and pod subnet with it.
///
/// Idempotent: an agent already active against the same server is left alone --
/// K3s reads `config.yaml` once at start, so rewriting it under a running agent
/// would leave the file and the process disagreeing until the next restart. The
/// skip happens before the token is fetched, because a node that is already a
/// member must not need an admitter to answer.
/// 本机是不是已经在集群的 node 列表里。判据是 API 的回答，不是本机文件：
/// agent active 时 k3s 已经写好 kubeconfig，`kubectl get node <hostname>` 成功
/// 就是"在"。读不到按"不在"——最坏是一次幂等的重加入。
async fn node_is_in_cluster() -> bool {
    let hostname = std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok().map(|s| s.to_lowercase()))
        .unwrap_or_default();
    if hostname.is_empty() {
        return false;
    }
    Command::new("kubectl")
        .args(["get", "node", &hostname, "-o", "name"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

async fn join_cluster() -> Result<()> {
    // A server must never add itself as an agent. The unit is only installed
    // on candidates, but a stale unit or an operator running `join` directly
    // would otherwise rewrite the server's own config and try to join itself.
    if unit_active("k3s").await {
        info!("本机已运行 K3s server；join 不把 server 自己加入为 agent");
        return Ok(());
    }
    let found = discovery::discover_server().await?;
    let server = found.server.clone();
    info!(
        "使用集群 server {server}（来源：{}）",
        found.source.as_str()
    );

    let mut node_ip = std::env::var("COGNEVA_NODE_IP").ok();
    let mut iface = std::env::var("COGNEVA_FLANNEL_IFACE").ok();
    // The overlay knows the address this machine joined with and the device
    // that carries it. Registering the VM's first NIC instead puts the node --
    // and its pod subnet -- on a network the cluster cannot reach, and asking
    // the operator for two per-machine values is the parameter the
    // zero-parameter join exists to remove.
    if node_ip.is_none() || iface.is_none() {
        if let Some((device, address)) = discovery::overlay_identity() {
            node_ip.get_or_insert(address);
            iface.get_or_insert(device);
        }
    }

    let active = Command::new("systemctl")
        .args(["is-active", "k3s-agent"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false);
    if discovery::join_already_done(active, node_is_in_cluster().await) {
        info!("已在 {server} 的集群中（k3s-agent active），跳过");
        // 已经入群的节点再跑一次，正是把缺失的站点注解补上的时刻：跳过的是
        // 安装，不是这台机器在集群里的身份。
        annotate_this_node().await;
        report_placement(&server).await;
        // 同一个理由也适用于 registries.yaml：站点缓存的 mirror 是这台机器
        // 的放置事实，不是安装的一次性副产物。旧节点第一次入群时若没有本站
        // cache，后来补建 cache 后再跑 join 就应该能补上 mirror，而不是因为
        // “已经入群”永远停在 writer 的 NodePort 上。
        refresh_registry_mirror(&server, Duration::ZERO).await;
        return Ok(());
    }
    let config_path = k3s_config_path();
    if config_path.exists() {
        std::fs::copy(&config_path, format!("{}.bak-join", config_path.display()))
            .with_context(|| format!("备份 {} 失败", config_path.display()))?;
    }

    let admission = discovery::acquire_token(&server).await?;
    let token = admission.token.clone();
    let admitted_version = admission.k3s_version.clone();
    info!(token_source = %admission.source, "已取得加入凭证");

    if let Some(dir) = config_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        &config_path,
        cogneva_bootstrap::k3s_agent_config_yaml(
            &server,
            &token,
            node_ip.as_deref(),
            iface.as_deref(),
        ),
    )?;
    info!(
        "已写 agent 配置（server={server}, node-ip={node_ip:?}, flannel-iface={iface:?}）→ {K3S_CONFIG_PATH}"
    );

    if cn_mirror() {
        let registries_path = k3s_registries_path();
        if let Some(dir) = registries_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&registries_path, k3s_registries_yaml())?;
        info!(path = %registries_path.display(), "已写 docker.io 镜像站配置");
    }
    refresh_registry_mirror(&server, Duration::ZERO).await;

    // The agent's version must match the server's. Join has no kubectl to ask
    // the server, so the caller passes it when it knows it; without it the
    // install script picks the latest stable, which can be newer than the
    // server and violate the version skew policy.
    // The agent must run the server's version, and a blank machine has no way to
    // know it. Ask the server: the apiserver's /version is unauthenticated, and
    // the environment is only an override. Guessing the installer's default is
    // what puts an agent one minor version ahead of its server.
    let version = match std::env::var("COGNEVA_K3S_VERSION") {
        Ok(v) if !v.trim().is_empty() => Some(v),
        _ => admitted_version,
    };
    let version_env = match version {
        Some(v) => format!(" INSTALL_K3S_VERSION={v}"),
        None => {
            warn!("读不到 server 的版本，也未设置 COGNEVA_K3S_VERSION：agent 按安装脚本默认版本安装，可能与 server 不一致");
            String::new()
        }
    };
    // The peer identity is this machine's name in the overlay. Registering the
    // node under the kernel hostname instead would make the peer and the node
    // two names for one machine, and the admitter's "peer minus node" rule
    // would never see the peer become a node.
    let name_env = discovery::local_peer_id()
        .map(|id| format!(" K3S_NODE_NAME={id}"))
        .unwrap_or_default();
    let base_env = format!("K3S_URL={server} K3S_TOKEN={token}{version_env}{name_env}");
    // Joining runs the same installer as the server path, so it must also skip
    // the SELinux policy RPM when the kernel has no policy state. Without this
    // an OpenCloudOS peer passes admission and then fails inside the installer,
    // leaving the join unit to restart forever.
    let install_env = k3s_install_environment(&base_env, selinux_disabled());
    let download = |url: &str| {
        format!(
            "curl -fsSL --connect-timeout 15 --speed-limit 1 --speed-time 60 --retry 2 -o /tmp/cogneva-k3s-install.sh {url}"
        )
    };
    // A CN host without the explicit flag fails on the first hop (the
    // installer script itself), before any mirror switch inside it can help.
    // Fetching the Rancher CN script is therefore a separate fallback from
    // retrying the already-downloaded script with INSTALL_K3S_MIRROR=cn.
    let mut using_cn_script = cn_mirror();
    let script_url = if using_cn_script {
        K3S_INSTALL_SH_CN
    } else {
        K3S_INSTALL_SH_INTL
    };
    if let Err(first) = run("sh", &["-c", &download(script_url)]).await {
        if using_cn_script {
            return Err(first);
        }
        warn!(error = %first, "国际 K3s 安装脚本下载失败，改用国内镜像脚本");
        run("sh", &["-c", &download(K3S_INSTALL_SH_CN)]).await?;
        using_cn_script = true;
    }
    let mirrored = k3s_join_install_environment(using_cn_script, &base_env, selinux_disabled());
    let installed = run(
        "sh",
        &["-c", &format!("{mirrored} sh /tmp/cogneva-k3s-install.sh")],
    )
    .await;
    if let Err(first) = installed {
        if using_cn_script {
            return Err(first);
        }
        // The international release assets are the usual failure on a CN host
        // whose bootstrap did not carry an explicit mirror flag. Retry once
        // with the Rancher CN mirror instead of leaving the unit in a download
        // loop that restarts from zero every time.
        warn!(error = %first, "国际 K3s 安装源失败，改用国内镜像重试");
        run(
            "sh",
            &[
                "-c",
                &format!("INSTALL_K3S_MIRROR=cn {install_env} sh /tmp/cogneva-k3s-install.sh"),
            ],
        )
        .await?;
    }
    info!("agent 安装完成，已加入 {server}");
    annotate_this_node().await;
    report_placement(&server).await;
    // The label written above is what makes the controller build this site's
    // cache. Wait one controller interval so the first boot can point at it
    // instead of leaving the node on the writer's tunnel forever.
    refresh_registry_mirror(&server, REGISTRY_ENDPOINT_WAIT).await;
    Ok(())
}

/// Tell the admitter where this node sits so it can write the node label and
/// annotations the kubelet has no rights to write itself. Best-effort: the join
/// has already succeeded, and the next bootstrap run repairs a missed report.
async fn report_placement(server: &str) {
    let Some((site, iface, subnet)) = discovery::local_placement() else {
        warn!("算不出本机的站点放置，未上报 site/iface/subnet");
        return;
    };
    let Some(physical) = physical_site_for_join(&site).await else {
        warn!("读不到本机的物理站名，未上报 site/iface/subnet");
        return;
    };
    if discovery::record_placement(server, &site, &physical, &iface, &subnet).await {
        info!(site, iface, subnet, "admitter 已写入节点放置");
    } else {
        warn!(
            site,
            physical, iface, subnet, "放置上报失败；节点的 site/iface/subnet 可能缺失"
        );
    }
}

/// The physical-site label this node already carries, if it is already a node.
///
/// A repeat join must not relabel an existing site with the peer name: the
/// built-in worker peer is called `cogneva` but its cache key is `worker`.
/// Before the first join there is no node object, so the peer name is the only
/// reading available -- and for a new site that is exactly the right one.
async fn physical_site_for_join(role: &str) -> Option<String> {
    if role == "server" {
        return Some("server".to_string());
    }
    let peer = discovery::local_peer_id()?;
    let existing = Command::new("kubectl")
        .args([
            "get",
            "node",
            &peer,
            "-o",
            cogneva_bootstrap::SITE_LABEL_JSONPATH,
        ])
        .env("KUBECONFIG", K3S_KUBECONFIG)
        .stdin(Stdio::null())
        .output()
        .await;
    if let Ok(output) = existing {
        if output.status.success() {
            let label = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !label.is_empty() {
                return Some(label);
            }
        }
    }
    Some(peer)
}

/// The `node-io` subcommand: derive this host's writeback watermarks from the
/// reading handed over in the environment and write the drop-in, installing
/// nothing.
///
/// The install path writes the same file, but from inside the K3s-install
/// branch, which returns as soon as a cluster answers. On a host that already
/// has one that condition is false forever: the derivation is in the tree and
/// the file is never on the disk, and both look like the work was done. This is
/// the same derivation and the same write, reachable without the install.
///
/// A missing reading is an error here rather than the quiet "keep the kernel's
/// own watermarks" the install path settles for. Whoever runs this command ran
/// it for the sole purpose of that write; returning success without it would
/// report a file that is not there.
async fn node_io_subcommand() -> Result<()> {
    let mem_total_mb = host_mem_total_mb();
    if mem_total_mb == 0 {
        bail!("读不到 /proc/meminfo 的 MemTotal：脏页水位要按内存总量推导，缺它推不出来");
    }
    let Some((rate, reading)) = node_io_reading_input() else {
        bail!(
            "读数不齐，什么都没写：node-io 的整个目的就是 {}，\
             需 COGNEVA_NODE_IO_WRITE_BYTES_PER_SEC 连同 _DEVICE / _WINDOW / \
             _BUSY_PERCENT / _MEASURED_AT 一起给",
            cogneva_bootstrap::NODE_IO_SYSCTL_FILE
        );
    };
    let disk = cogneva_bootstrap::node_disk_io(rate, mem_total_mb);
    write_node_io_sysctl_dropin(&disk, &reading).await
}

/// `governance`: put the tree's ResourceQuota/LimitRange onto the cluster.
///
/// The two faces that could carry them both decline by design. The rollout loop
/// skips governance kinds, because replaying a committed default every revision
/// would overwrite a ceiling someone tuned. The install face applies the whole
/// rendered directory, but only while installing — and re-running the installer
/// on a live cluster is not something an operator does to move one number.
///
/// So a ceiling raised in the tree has no carrier between those moments, and the
/// cluster keeps admitting against the old one. This command is the carrier. It
/// reads the number from the rendered artifacts and from nowhere else: an
/// environment override here would recreate exactly the gap it exists to close.
///
/// Refusing an empty selection matters. A profile whose `resourceGovernance` is
/// disabled renders no such object, so "nothing to apply" and "applied" would
/// otherwise print the same success while the cluster stayed untouched.
async fn governance_subcommand() -> Result<()> {
    let repo_root = std::env::var(REPO_ROOT_ENV).unwrap_or_else(|_| ".".into());
    let profile = match std::env::var("COGNEVA_GOVERNANCE_PROFILE") {
        Ok(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => {
            // 探测而不是 `detect_profile`：后者在非 K3s 分支里会顺手建默认
            // StorageClass，而这条命令除了 apply 什么都不该改。
            if !probe_is_k3s().await {
                bail!(
                    "当前集群不是 K3s，调不出对应的渲染产物：\
                     请用 COGNEVA_GOVERNANCE_PROFILE 指定 k3s-single / k3s-multi / k8s-standard"
                );
            }
            if probe_nodes().await > 1 {
                "k3s-multi".to_string()
            } else {
                "k3s-single".to_string()
            }
        }
    };
    let dir = Path::new(&repo_root)
        .join(RENDERED_DEPLOY_SUBDIR)
        .join(&profile);
    let mut files: Vec<(String, String)> = Vec::new();
    let entries = std::fs::read_dir(&dir)
        .with_context(|| format!("渲染产物目录不存在或不可读：{}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        let is_manifest = matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("yaml") | Some("yml")
        );
        if is_manifest {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("读不了 {}", path.display()))?;
            files.push((path.display().to_string(), text));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let docs =
        cogneva_bootstrap::governance_documents(&files).map_err(|e| anyhow::anyhow!("{e}"))?;
    if docs.trim().is_empty() {
        bail!(
            "{} 里没有 ResourceQuota/LimitRange：这个 profile 未声明治理对象\
             （resourceGovernance.enabled=false），没有可投射的东西",
            dir.display()
        );
    }
    let objects = docs.split("---\n").filter(|d| !d.trim().is_empty()).count();
    info!(profile = %profile, objects, "apply 渲染产物里的治理对象");
    run_with_stdin("kubectl", &["apply", "-f", "-"], &docs).await
}

/// Report the nodes whose allocatable memory equals their capacity.
///
/// Kubelet derives allocatable from capacity minus kubeReserved, systemReserved
/// and the hard eviction threshold, so an equality says all three are unset:
/// the node keeps nothing back for the work outside the cluster, and with no
/// memory threshold it never reports MemoryPressure either -- nothing stops a
/// pod from taking the memory the host itself needs, and the kernel is left to
/// decide by paging. Read from the cluster rather than from the config file
/// that was written: a file that exists says the settings were meant to apply,
/// not that the kubelet ever read them (K3s reads its config once, at first
/// start, and kubespray takes its numbers from the host_vars handed to the
/// playbook). The same equality is what the `node_without_memory_reserve` rule
/// watches from inside the cluster; this is the same reading taken at the one
/// moment the installer can act on it.
async fn warn_if_nodes_hold_back_nothing() {
    let out = Command::new("kubectl")
        .args([
            "get",
            "nodes",
            "-o",
            "custom-columns=NAME:.metadata.name,\
             CAPACITY:.status.capacity.memory,\
             ALLOCATABLE:.status.allocatable.memory",
            "--no-headers",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    let accounts = match out {
        Ok(o) if o.status.success() => {
            cogneva_bootstrap::parse_node_memory_accounts(&String::from_utf8_lossy(&o.stdout))
        }
        _ => Vec::new(),
    };
    if accounts.is_empty() {
        // No reading is not a clean reading: whoever reads this log should not
        // take the silence for "every node holds memory back".
        warn!(
            "读不到任何节点的内存账（kubectl get nodes 未返回 capacity/allocatable）：\
             节点是否有内存预留与 memory.available 驱逐阈值本次未被判定"
        );
        return;
    }
    for account in accounts.iter().filter(|a| a.holds_back_nothing()) {
        warn!(
            "节点 {} 没有为非 Pod 进程预留任何内存（capacity == allocatable == {}Ki）：\
             容器可以吃掉整机内存，且 memory.available 驱逐阈值不生效（内核只能换页，\
             节点也不会进入 MemoryPressure）。写入配置后需重启 kubelet 才生效，\
             这一步不在元启动里自动做",
            account.node, account.allocatable_kib
        );
    }
}

/// 集群里所有节点能给 Pod 排的额度：合计与单节点最大各一份。
///
/// 合计回答「这台集群一共装得下多少」，单节点最大的那一份回答「一个副本有没有地方
/// 落」——前者够而后者不够时（例如一个 6Gi 的 Pod 摆在两台 3Gi 的机器上），合计
/// 是够的，可它一个节点都排不进去。
struct NodeCapacity {
    nodes: usize,
    cpu_millicores: u64,
    memory_bytes: u64,
    largest_cpu_millicores: u64,
    largest_memory_bytes: u64,
}

/// 读一次节点的 `status.allocatable`。读不到返回 `None`——调用方据此说“这一次没判”，
/// 而不是把 0 当成“装不下”。
async fn node_capacity() -> Option<NodeCapacity> {
    let out = Command::new("kubectl")
        .args(["get", "nodes", "-o", "json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let items = list.get("items")?.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut capacity = NodeCapacity {
        nodes: items.len(),
        cpu_millicores: 0,
        memory_bytes: 0,
        largest_cpu_millicores: 0,
        largest_memory_bytes: 0,
    };
    for node in items {
        let allocatable = node.get("status")?.get("allocatable")?;
        let cpu = allocatable.get("cpu").and_then(|v| v.as_str())?;
        let memory = allocatable.get("memory").and_then(|v| v.as_str())?;
        let cpu = cogneva_bootstrap::quantity_millicores(cpu)?;
        let memory = cogneva_bootstrap::quantity_bytes(memory)?;
        capacity.cpu_millicores += cpu;
        capacity.memory_bytes += memory;
        capacity.largest_cpu_millicores = capacity.largest_cpu_millicores.max(cpu);
        capacity.largest_memory_bytes = capacity.largest_memory_bytes.max(memory);
    }
    Some(capacity)
}

/// 交付之前把这份 profile 的 request 与节点可分配量比一次。
///
/// 2026-11-19 真机实测：网关的 request 是 6Gi（按带模型权重时的稳态定的），而那台
/// 机器的 allocatable 实测只有 5.5Gi。清单照样下发，新副本排在 Pending，十分钟后平台在自己的
/// 进度死线上写下 ProgressDeadlineExceeded，安装以「部署未就绪」收尾——真正的病因
/// （这台机器装不下这个 profile）一次都没被说出来，而它是下发之前就能读到的事实。
///
/// 判据是必要条件：不管机器上还跑着什么，剩余可排的量都不会超过 allocatable 合计；
/// 清单要的比它还多，就一定有 Pod 排不上。读不到节点账时不判——没有读数不是干净读数。
async fn ensure_profile_fits_nodes(profile: Profile) -> Result<()> {
    let dir = rendered_manifest_dir(profile);
    if !dir.is_dir() {
        // 目录缺失由投递那一侧报（它知道缺的是哪条路径、该怎么补），这里不抢着说。
        return Ok(());
    }
    let mut files: Vec<(String, String)> = Vec::new();
    for entry in
        std::fs::read_dir(&dir).with_context(|| format!("读不到渲染产物目录 {}", dir.display()))?
    {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("读不到渲染产物 {}", path.display()))?;
        files.push((name, text));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let Some(capacity) = node_capacity().await else {
        warn!(
            "读不到节点的 allocatable（kubectl get nodes 没给出可解析的账）：\
             这份 profile 的 request 合计装不装得下这台机器本次未被判定"
        );
        return Ok(());
    };
    let demands = cogneva_bootstrap::workload_requests(&files, capacity.nodes as u64)
        .map_err(anyhow::Error::msg)?;
    if demands.is_empty() {
        warn!("渲染产物里没有任何常驻工作负载的 request 可读，装不装得下本次未被判定");
        return Ok(());
    }
    let requested_cpu: u64 = demands.iter().map(|d| d.total_cpu_millicores()).sum();
    let requested_memory: u64 = demands.iter().map(|d| d.total_memory_bytes()).sum();
    let fits_in_total =
        requested_memory <= capacity.memory_bytes && requested_cpu <= capacity.cpu_millicores;
    // 合计够不等于排得上：一个副本要的量超过任何单个节点能给的，它就永远 Pending，
    // 而所有副本都排好的账加起来可能仍然装得上。
    let no_room_anywhere: Vec<&cogneva_bootstrap::WorkloadDemand> = demands
        .iter()
        .filter(|d| {
            d.cpu_millicores > capacity.largest_cpu_millicores
                || d.memory_bytes > capacity.largest_memory_bytes
        })
        .collect();
    if fits_in_total && no_room_anywhere.is_empty() {
        return Ok(());
    }
    let mut rows: Vec<&cogneva_bootstrap::WorkloadDemand> = demands.iter().collect();
    rows.sort_by_key(|d| std::cmp::Reverse(d.total_memory_bytes()));
    let listing: Vec<String> = rows
        .iter()
        .map(|d| {
            format!(
                "  {} ×{}：{} 核 / {}",
                d.workload,
                d.replicas,
                format_millicores(d.total_cpu_millicores()),
                format_gib(d.total_memory_bytes())
            )
        })
        .collect();
    let mut verdict = String::new();
    if !fits_in_total {
        verdict.push_str(&format!(
            "按 request 合计要 {} 核 / {}，节点可分配量只有 {} 核 / {}。",
            format_millicores(requested_cpu),
            format_gib(requested_memory),
            format_millicores(capacity.cpu_millicores),
            format_gib(capacity.memory_bytes),
        ));
    }
    if !no_room_anywhere.is_empty() {
        let names: Vec<String> = no_room_anywhere
            .iter()
            .map(|d| {
                format!(
                    "{}（一个副本要 {} 核 / {}）",
                    d.workload,
                    format_millicores(d.cpu_millicores),
                    format_gib(d.memory_bytes)
                )
            })
            .collect();
        verdict.push_str(&format!(
            "其中 {} 的单个副本就超过最大的那一个节点的可分配量（{} 核 / {}），\
             排不到任何节点上。",
            names.join("、"),
            format_millicores(capacity.largest_cpu_millicores),
            format_gib(capacity.largest_memory_bytes),
        ));
    }
    bail!(
        "这个 profile 装不下这台机器（{} 个节点）：{verdict}\
         清单下发后会有 Pod 长时间 Pending，而平台只会在自己的进度死线上判一次失败。\
         各工作负载要的量：\n{}\n\
         要么给机器加内存，要么把这些 request 降到这台机器量得下的值",
        capacity.nodes,
        listing.join("\n")
    )
}

fn format_millicores(millicores: u64) -> String {
    let cores = millicores as f64 / 1000.0;
    if cores.fract() == 0.0 {
        format!("{}", cores as u64)
    } else {
        format!("{cores:.2}")
    }
}

fn format_gib(bytes: u64) -> String {
    format!("{:.1}GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

async fn install_k3s(hw: &Hardware) -> Result<()> {
    if cluster_ready().await {
        info!("检测到可用集群，跳过 K3s 安装");
        return Ok(());
    }
    info!("安装 K3s（官方脚本）...");
    if cn_mirror() {
        write_k3s_registries_cn()?;
    }
    write_k3s_qos_config(hw.mem_total_mb, hw.cpu_cores)?;
    write_k3s_kubelet_image_gc_dropin()?;
    if let Some((rate, reading)) = node_io_reading_input() {
        let disk = cogneva_bootstrap::node_disk_io(rate, hw.mem_total_mb);
        write_node_io_sysctl_dropin(&disk, &reading).await?;
    }
    let env = if cn_mirror() {
        "INSTALL_K3S_MIRROR=cn"
    } else {
        ""
    };
    run_k3s_install_script(cn_mirror(), env).await?;
    // 等的是 apiserver 自己答话，不是「等满一分钟」。收尾只有两种：它答了，或者
    // unit 自己说了失败（`systemctl is-active` 报 failed，或 k3s 二进制不在）。
    // 「起得慢」不构成收尾——慢与起不来是两件事，前者不该被杀。
    wait_for_evidence(
        "K3s 集群",
        "bootstrap:k3s-ready",
        KUBECONFIG_READY_INTERVAL,
        K3sSettle,
    )
    .await?;
    write_kubeconfig()?;
    Ok(())
}

/// 等一个外部系统自己说出结局：`Done` 或 `Failed`。这里没有「等多久」。
///
/// 从前这两处各有一道钟（30 拍 × 2 秒、60 拍 × 5 秒），越过就判装机失败；实测这台
/// 4 核机器上 k3s 从起服务到答话用了一分多钟，第一次装机于是被自己的墙判死，而集群
/// 一分钟后就自己好了。所以这一版没有墙可调：结局只有被等的那个系统说的话算数。
///
/// 每读到**新**状态印一行——那是读数，让人看见它走到哪一步；判停仍走同一条律：只有
/// 量到过「它还在干活时静默过多久」才可能收尾（[`cog_core::declared_wall::stall_any`]），
/// 量不到就一直等。读失败只说明这一眼看不清，不算「没动」。
async fn wait_for_evidence<P>(
    what: &str,
    channel: &str,
    poll: Duration,
    mut probe: P,
) -> Result<P::State>
where
    P: cog_core::declared_wall::SettleProbe,
    P::State: std::fmt::Display,
{
    use cog_core::declared_wall::Step;
    let started = std::time::Instant::now();
    let mut last: Option<P::State> = None;
    loop {
        match probe.step().await {
            Ok(Step::Done(done)) => {
                info!("{what} 就绪（等了 {}s）", started.elapsed().as_secs());
                return Ok(done);
            }
            Ok(Step::Failed(why)) => {
                bail!(
                    "{what} 没成，它自己说的：{why}（等了 {}s）",
                    started.elapsed().as_secs()
                )
            }
            Ok(Step::Moving(state)) => {
                if last.as_ref() != Some(&state) {
                    info!("{what} 还在等：{state}");
                    cog_core::progress::mark(channel);
                    last = Some(state);
                }
            }
            Err(e) => warn!("读不到 {what} 的状态（这一拍不判，继续等）：{e}"),
        }
        if let Some((silent, bound)) = cog_core::declared_wall::stall_any(&[channel]) {
            bail!(
                "{what} {} {}s, past the measured {}s window",
                cog_core::declared_wall::STALL_VERDICT_MARKER,
                silent.as_secs(),
                bound.as_secs()
            );
        }
        tokio::time::sleep(poll).await;
    }
}

/// systemd 把 unit 判失败时 `ActiveState` 的那一格。写一次，两处读它：
/// 第二次抄写不会跟着第一次改，而漂移的表现是「一边认得出失败、另一边永远等下去」。
const K3S_UNIT_FAILED: &str = "ActiveState=failed";

/// K3s 起来了没有：读 apiserver 答不答话，以及 unit 自己说不说失败。
///
/// 状态里带上 unit 的 `ActiveState` 与重启次数：它们变了就是「还在动」，控制律据此
/// 记一拍。这两格也是判词里唯一能让「它还在爬」与「它卡在同一个地方」分开的读数。
struct K3sSettle;

impl cog_core::declared_wall::SettleProbe for K3sSettle {
    type State = String;

    async fn step(&mut self) -> Result<cog_core::declared_wall::Step<String>, String> {
        use cog_core::declared_wall::Step;
        if cluster_ready().await {
            return Ok(Step::Done("apiserver answers".into()));
        }
        let out = Command::new("systemctl")
            .args(["show", "-p", "ActiveState", "-p", "NRestarts", "k3s"])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("无法执行 systemctl show k3s: {e}"))?;
        let readout = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let active_failed = readout.contains(K3S_UNIT_FAILED);
        let unit_absent = readout.is_empty();
        let binary_absent = !Path::new("/usr/local/bin/k3s").exists();
        if active_failed || (unit_absent && binary_absent) {
            return Ok(Step::Failed(if readout.is_empty() {
                "k3s unit 不在，安装脚本也没留下 /usr/local/bin/k3s".to_string()
            } else {
                format!("k3s.service 报 failed（{readout}），看 journalctl -u k3s")
            }));
        }
        Ok(Step::Moving(if readout.is_empty() {
            "k3s unit 还没有状态可读".to_string()
        } else {
            readout
        }))
    }
}

/// K3s 落 kubeconfig 的位置。
const K3S_KUBECONFIG: &str = "/etc/rancher/k3s/k3s.yaml";

/// 这次运行里 KUBECONFIG 是引导器自己指的，不是操作者给的。
///
/// 与 `adopt_k3s_kubeconfig` 配套：`write_kubeconfig` 不能把它当成「操作者已指定」
/// 而跳过落位——那样操作者自己在 shell 里敲 kubectl 时又找不到集群了。
static KUBECONFIG_ADOPTED: AtomicBool = AtomicBool::new(false);

/// 要不要把 KUBECONFIG 指到 K3s 落的那份上：没人指定（或指定成空）时，文件在就要。
///
/// 单独成函数是为了让判据能脱离环境变量被读：`cargo test` 里的环境是别的进程的，
/// 改它只会让并行跑的用例互相看见。
fn should_adopt_k3s_kubeconfig(explicit: Option<&str>, k3s_file: bool) -> bool {
    let unset = explicit.is_none_or(|v| v.trim().is_empty());
    unset && k3s_file
}

/// 操作者有没有指定 KUBECONFIG。
///
/// 名字只在这里写一遍：`adopt_k3s_kubeconfig` 与 `write_kubeconfig` 都读它。两处
/// 各写一份时改名只会改一处，另一处照旧读一个再也没人设置的名字，而「读不到」
/// 在调用点上与「本来就没配」同形。
fn kubeconfig_env() -> Option<String> {
    std::env::var("KUBECONFIG").ok()
}

/// 让子进程里的 kubectl / helm 找得到集群。
///
/// K3s 只写 `/etc/rancher/k3s/k3s.yaml`，kubectl 默认读 `$KUBECONFIG` 或
/// `~/.kube/config`。宿主上若已经有一份**独立安装的** kubectl（不是 k3s 的软链），
/// 它不会自己去读 K3s 那份，于是一个明明在答话的集群，从引导器看永远是
/// "connection refused localhost:8080"——实测这台机器就是这样：k3s 装好后
/// 节点早已 Ready，引导器却在「等集群答话」上永远等不到，而且越等越像「集群起不来」。
fn adopt_k3s_kubeconfig() {
    let explicit = kubeconfig_env();
    if !should_adopt_k3s_kubeconfig(explicit.as_deref(), Path::new(K3S_KUBECONFIG).is_file()) {
        return;
    }
    std::env::set_var("KUBECONFIG", K3S_KUBECONFIG);
    KUBECONFIG_ADOPTED.store(true, Ordering::Relaxed);
    info!("KUBECONFIG 未指定，改读 K3s 落下的 {K3S_KUBECONFIG}");
}

/// 把 K3s 生成的 kubeconfig 接到标准位置。
///
/// K3s 只写 /etc/rancher/k3s/k3s.yaml，而 helm / kubectl 默认读 $KUBECONFIG 或
/// ~/.kube/config。缺这一步时 helm 在 K3s 上根本连不上集群——错误信息是
/// "Kubernetes cluster unreachable"，看起来像集群没起来，实际只是没人告诉 helm
/// 去哪找 kubeconfig。这里落一份标准位置的副本（权限 0600，kubeconfig 等价于
/// 集群管理员凭证），k3s 的原始文件保持不动。
fn write_kubeconfig() -> Result<()> {
    let src = Path::new(K3S_KUBECONFIG);
    if !src.is_file() {
        return Ok(());
    }
    if kubeconfig_env().is_some() && !KUBECONFIG_ADOPTED.load(Ordering::Relaxed) {
        info!("KUBECONFIG 已由环境显式指定，跳过 kubeconfig 落位");
        return Ok(());
    }
    let home = home_dir(std::env::var("HOME").ok().as_deref())
        .context("读不到当前用户的家目录，kubeconfig 无处可落（可用 KUBECONFIG 显式指定）")?;
    let dir = home.join(".kube");
    let dst = dir.join("config");
    if dst.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::copy(src, &dst).context("复制 kubeconfig 到 ~/.kube/config 失败")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o600))?;
    }
    std::env::set_var("KUBECONFIG", &dst);
    info!("kubeconfig 已落位: {}", dst.display());
    Ok(())
}

/// 当前用户的家目录：`$HOME` 优先，没设时按运行者的 uid 去 passwd 里查。
///
/// 曾经这里回落到 `/root`：那是「以 root 装」这一种情形的家目录，写成了别的
/// 情形下的答案。以别的用户跑、又没有 `$HOME` 时，它会把 kubeconfig 往一个
/// 自己无权写、也对 helm 无意义的目录里放。`std::env::home_dir` 问的是这台
/// 机器上「我是谁」，答案跟着运行者走，不跟着这台机器的安装方式走。
fn home_dir(home_env: Option<&str>) -> Option<PathBuf> {
    match home_env.map(str::trim).filter(|v| !v.is_empty()) {
        Some(home) => Some(PathBuf::from(home)),
        None => std::env::home_dir(),
    }
}

/// CN 模式预置 K3s containerd 镜像站配置。K3s 系统镜像（coredns /
/// local-path-provisioner / pause 等）全走 docker.io，CN 空白机直连必爬
/// （2026-08-05 嵌套回归实测：coredns 23MB 镜像直连拉 10 分钟）。
/// 必须在 k3s 首次启动前写入；加入的 agent 由它自己的 join 路径预置同一文件。
/// endpoint 多列几家，containerd 按序自动回退，单站故障不阻塞装机。
fn write_k3s_registries_cn() -> Result<()> {
    std::fs::create_dir_all("/etc/rancher/k3s")?;
    std::fs::write("/etc/rancher/k3s/registries.yaml", k3s_registries_yaml())?;
    info!("已预置 K3s registries.yaml（docker.io 多镜像站候选）");
    Ok(())
}

/// K3s 多节点供给：本机先成为 server，其余节点经自发现加入。
///
/// 这里没有目标列表，也没有到节点的 SSH：节点自己按发现阶梯找到 server 并以 agent
/// 加入（admitter 的候选是「可信 peer − 已是 node」）。本函数只负责让这一台成为
/// server；已有集群时不重装，但仍补写本节点的放置事实——重跑是修复旧节点缺少
/// `cogneva.site` label 的时机，否则它的站点工作负载会永远 Pending。
async fn ensure_multi_node_cluster(hw: &Hardware) -> Result<()> {
    if cluster_ready().await {
        annotate_this_node().await;
        return Ok(());
    }
    install_k3s(hw).await?;
    // 这一台先 Ready；其余节点自己加入，不等它们——人工清单已经没有了。
    wait_all_nodes_ready(1).await?;
    annotate_this_node().await;
    Ok(())
}

/// 节点齐了没有：读 `kubectl get nodes` 的逐行状态，读不出来算「这一眼看不清」。
///
/// 直接证据只有一条：本机这一副的 k3s unit 说自己失败（单节点装机时那副就是全部）。
/// 别的节点的 kubelet 还没 Ready 不是失败，是还没到——它自己会把原因写在 Node 的
/// 条件里，而那一条正是状态格里的内容：变了就算在动。
async fn wait_all_nodes_ready(expected: usize) -> Result<()> {
    info!("等待 {expected} 个节点全部 Ready...");
    let state = wait_for_evidence(
        "节点就绪",
        "bootstrap:nodes-ready",
        NODES_READY_INTERVAL,
        NodesSettle { expected },
    )
    .await?;
    info!("全部节点 Ready: {state}");
    Ok(())
}

struct NodesSettle {
    expected: usize,
}

impl cog_core::declared_wall::SettleProbe for NodesSettle {
    type State = String;

    async fn step(&mut self) -> Result<cog_core::declared_wall::Step<String>, String> {
        use cog_core::declared_wall::Step;
        let out = Command::new("kubectl")
            .args(["get", "nodes", "--no-headers"])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("无法执行 kubectl get nodes: {e}"))?;
        if out.status.success() {
            let readout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let ready = readout
                .lines()
                .filter(|line| line.split_whitespace().nth(1) == Some("Ready"))
                .count();
            if ready >= self.expected {
                return Ok(Step::Done(readout));
            }
            if self.expected == 1 && local_k3s_unit_failed().await {
                return Ok(Step::Failed(format!(
                    "本机 k3s.service 报 failed，节点不会自己变 Ready（{readout}）"
                )));
            }
            return Ok(Step::Moving(readout));
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "kubectl get nodes 没有报错也没有输出".to_string()
        } else {
            stderr
        })
    }
}

/// 本机这一副的 k3s unit 有没有自己说失败。只有它说失败才算证据；读不到不算。
async fn local_k3s_unit_failed() -> bool {
    let out = Command::new("systemctl")
        .args(["show", "-p", "ActiveState", "k3s"])
        .stdin(Stdio::null())
        .output()
        .await;
    out.map(|o| String::from_utf8_lossy(&o.stdout).contains(K3S_UNIT_FAILED))
        .unwrap_or(false)
}

async fn ensure_buildah() -> Result<()> {
    if command_exists("buildah").await {
        info!("buildah 已安装");
        return Ok(());
    }
    info!("安装 buildah...");
    // 预编译引导器路径不经过 bootstrap.sh 的 ensure_cc，需要自己把 apt 源换到
    // 国内镜像；已在 shell 层换过时这里按标记文件跳过（幂等）。
    apt::ensure_cn_apt_mirror(cn_mirror()).await?;
    run("apt-get", &["update"]).await?;
    run("apt-get", &["install", "-y", "buildah"]).await?;
    Ok(())
}

/// 预编译引导器不经 shell 装基础工具；自进化 bare 仓库 seed 与镜像源码回退
/// 构建都要 git。源码构建回退路径由 bootstrap.sh 的 ensure_cc 兜底，这里覆盖
/// 预编译路径：按包管理器自动安装，装不上报错提示手动安装。
async fn ensure_git() -> Result<()> {
    if command_exists("git").await {
        return Ok(());
    }
    info!("未检测到 git，尝试自动安装...");
    apt::ensure_cn_apt_mirror(cn_mirror()).await?;
    let managers: &[(&str, &[&str])] = &[
        ("apt-get", &["apt-get", "install", "-y", "git"]),
        ("dnf", &["dnf", "install", "-y", "git"]),
        ("yum", &["yum", "install", "-y", "git"]),
        ("apk", &["apk", "add", "git"]),
    ];
    for (mgr, args) in managers {
        if !command_exists(mgr).await {
            continue;
        }
        if *mgr == "apt-get" {
            cog_core::ignore_lost!(run("apt-get", &["update"]).await);
        }
        if run(args[0], &args[1..]).await.is_ok() && command_exists("git").await {
            info!("git 已安装");
            return Ok(());
        }
    }
    bail!("git 不可用且自动安装失败，请手动安装 git 后重新运行引导器");
}

/// 上游公开仓库的两个镜像。可达性按主机不对称——实测本集群内 github 间歇黑洞
/// 而 gitee 秒级应答——所以凡按序尝试的地方都从这一份取地址，不各写一份字面量。
const GIT_MIRROR_GITHUB: &str = "https://github.com/hcipengm/cogneva.git";
const GIT_MIRROR_GITEE: &str = "https://gitee.com/hcipengm/cogneva.git";

/// 自进化 git 远程：evolution worker 的 hostPath bare 仓库（沙盒与宿主双向同步
/// 通道，清单里写死 /var/lib/cogneva-data/git-remote）。空白机上该目录不存在
/// 会导致 evolution Pod FailedMount，必须在部署清单前创建并 seed 源码。
///
/// bare 仓库直接从上游公开仓库**完整** clone（含全部历史与 tag），与多节点/PVC
/// 模式 initContainer 的 seed 行为一致。不能从节点源码 clone：bootstrap 取码是
/// `--depth 1` 浅克隆、tarball 路径连 .git 都没有，会把进化中央仓库也变成浅/
/// 零历史——进化需要完整历史做 log/blame/tag/基线对齐。节点源码（浅克隆）仍供
/// 编译引导器与 apply 清单，与进化 bare 解耦。
/// 进化中央 bare 仓在数据卷上的位置，两处 clone 都从这里取。
///
/// chart 的 `evolution.gitRemote.hostPath` 指向同一个目录。各写一份字面量时，
/// 改名只会让其中一处克隆到一棵空仓——进化那边读到的不是报错，而是「没有历史」，
/// 与「这个部署还没 seed」同形。
const GIT_REMOTE_SUBDIR: &str = "git-remote";

/// 单节点 profile 把宿主上的权重目录直挂进网关 Pod（`modelWeights.hostPath`，
/// 见 `profiles/k3s-single.yaml`）。卷声明是 `type: Directory`：目录不存在时
/// Pod 直接 FailedMount，而空白机上还没有任何东西往这个目录里放过权重，于是
/// 「权重还没落地」长成了「装不上」。
///
/// 这里先把目录建出来，但**建出空目录不等于有权重**：加载器在目录里找不到 ONNX
/// 时明确拒绝并写下原因（`crates/cog-memory/tests/mounted_cache_dir_requires_weights.rs`），
/// 向量能力缺席、进程照常起来。权重本身由 `deploy/scripts/fetch-model-weights.sh`
/// 落地（bge-m3 与 reranker 各跑一次）。
const MODEL_WEIGHTS_HOST_DIR: &str = "/srv/cogneva/models/fastembed";

fn ensure_model_weights_dir() -> Result<()> {
    let dir = Path::new(MODEL_WEIGHTS_HOST_DIR);
    std::fs::create_dir_all(dir)
        .with_context(|| format!("建不出权重挂载目录 {}", dir.display()))?;
    let empty = std::fs::read_dir(dir)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true);
    if empty {
        info!(
            dir = %dir.display(),
            "权重目录是空的：这个部署没有向量检索与精排；要启用就跑 \
             deploy/scripts/fetch-model-weights.sh（bge-m3 与 reranker 各一次）"
        );
    }
    Ok(())
}

/// chart 预渲染产物的目录：元启动按 profile 从这里读 standalone YAML。
const RENDERED_DEPLOY_SUBDIR: &str = "deploy/rendered";

/// Fixed delivery content assets embedded in the binary (interim path; moves to
/// deploy/assets/files with the chart deletion). One const so the move is one line.
const FIXED_CONTENT_ASSET_DIR: &str = "deploy/helm/cogneva/files";
const DELIVERY_ASSET_DIR: &str = "deploy/assets";

/// chart 的基础 values。命名空间与几条网络适配都从这里读，各拼一遍时改另一处
/// 只会让其中一条对着一个不存在的文件，读失败在那条路径上是一句「读不到配置」。
const CHART_VALUES_FILE: &str = "deploy/helm/cogneva/values.yaml";

/// KVM 设备节点。硬件探测报它、Firecracker 安装再判一次「能不能装」：两处各写
/// 一遍时，改名只会让其中一处永远报「KVM 不可用」。
const KVM_DEVICE: &str = "/dev/kvm";

fn git_remote_dir() -> PathBuf {
    Path::new(&cog_core::paths::data_dir()).join(GIT_REMOTE_SUBDIR)
}

async fn ensure_git_remote() -> Result<()> {
    let remote = git_remote_dir();
    if remote.join("HEAD").exists() {
        info!("git-remote bare 仓库已存在，跳过");
        return Ok(());
    }
    if let Some(parent) = remote.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // 地址与 chart evolution.gitRemote.seedUrls 同源；主地址取实测更快的一家，
    // 失败回落另一地址。
    let primary = preferred_git_mirror().await;
    let fallback = if primary == GIT_MIRROR_GITEE {
        GIT_MIRROR_GITHUB
    } else {
        GIT_MIRROR_GITEE
    };
    info!(
        "初始化自进化 git 远程仓库（从上游完整 clone）→ {}",
        remote.display()
    );
    for url in [primary, fallback] {
        // 失败重试前清掉半截 clone 产物，避免下次 clone 因目录非空报错。
        cog_core::ignore_lost!(std::fs::remove_dir_all(&remote));
        match run("git", &["clone", "--bare", url, &remote.to_string_lossy()]).await {
            Ok(()) => {
                info!("git-remote bare 已从 {url} seed");
                return Ok(());
            }
            Err(e) => warn!("从 {url} clone git-remote bare 失败：{e}，尝试下一地址"),
        }
    }
    bail!("无法从任一上游地址 clone git-remote bare 仓库");
}

async fn ensure_firecracker() -> Result<()> {
    if !Path::new(KVM_DEVICE).exists() {
        warn!("KVM 不可用（/dev/kvm 缺失），跳过 Firecracker 安装；沙盒保持 K8s Pod 形态");
        return Ok(());
    }
    if command_exists("firecracker").await {
        info!("firecracker 已安装");
        return Ok(());
    }
    info!("安装 firecracker（官方 release）...");
    let version = "v1.7.0";
    let arch = std::env::consts::ARCH;
    let url = format!(
        "https://github.com/firecracker-microvm/firecracker/releases/download/{version}/firecracker-{version}-{arch}.tgz"
    );
    // 可选组件：用 OPTIONAL 档（短总超时），拿不到就降级——它挂着 MicroVM 沙盒的
    // 形态，不挂整台机器的安装。过去这里没有总超时，墙前会一直不返回，
    // 装机就停在"安装 firecracker"这一行上。
    let dir = make_workdir("firecracker")?;
    let tgz = dir.join("firecracker.tgz");
    let outcome = async {
        curl_to_file(&url, &tgz, download::OPTIONAL).await?;
        run(
            "sh",
            &[
                "-c",
                &format!(
                    "tar -xzf '{tgz}' -C '{dir}' && install -m 0755 '{dir}/release-{version}-{arch}/firecracker-{version}-{arch}' /usr/local/bin/firecracker",
                    tgz = tgz.display(),
                    dir = dir.display(),
                ),
            ],
        )
        .await
    }
    .await;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    match outcome {
        Ok(()) => {
            info!("firecracker 安装完成");
            Ok(())
        }
        Err(e) => {
            warn!("firecracker 安装失败（{e:#}）；沙盒保持 K8s Pod 形态（可稍后手动安装并启用 microvm）");
            Ok(())
        }
    }
}

/// 应用拓扑产物目录：chart 预渲染的 profile standalone YAML（元启动读目录
/// kubectl apply，引导链零 helm 依赖）。
fn rendered_manifest_dir(profile: Profile) -> PathBuf {
    repo_root()
        .join(RENDERED_DEPLOY_SUBDIR)
        .join(profile.dir_name())
}

fn repo_root() -> PathBuf {
    PathBuf::from(std::env::var(REPO_ROOT_ENV).unwrap_or_else(|_| ".".to_string()))
}

/// 探测集群是否 K3s 发行版：节点 label node.kubernetes.io/instance-type=k3s
/// （K3s 安装时自动打）；取不到 label 时回看本机 /run/k3s（元启动自建
/// K3s 的 server/agent 节点必有）。
async fn probe_is_k3s() -> bool {
    let out = Command::new("kubectl")
        .args([
            "get",
            "nodes",
            "-o",
            "jsonpath={.items[*].metadata.labels.node\\.kubernetes\\.io/instance-type}",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    if let Ok(o) = out {
        if o.status.success()
            && String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .any(|t| t == "k3s")
        {
            return true;
        }
    }
    Path::new("/run/k3s").exists()
}

/// 标准 K8s 路径的 PVC 全部跟随集群默认 StorageClass（不绑定 Longhorn 等
/// 厂商），部署前硬校验默认 SC 存在；缺失即报错提示先装存储并设为默认。
async fn ensure_default_storage_class() -> Result<()> {
    let out = Command::new("kubectl")
        .args([
            "get",
            "sc",
            "-o",
            "jsonpath={.items[?(@.metadata.annotations.storageclass\\.kubernetes\\.io/is-default-class==\"true\")].metadata.name}",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await?;
    if String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .is_some()
    {
        return Ok(());
    }
    bail!(
        "集群没有默认 StorageClass。标准 K8s 路径的 PVC 全部跟随集群默认 SC，\
         请先安装 Longhorn 等存储供应并把它设为默认，例如：\n  \
         kubectl change sc <存储类名> -p '{{\"metadata\":{{\"annotations\":{{\
         \"storageclass.kubernetes.io/is-default-class\":\"true\"}}}}}}'"
    );
}

/// 交付前校验前门：要下发的 ingress 声明的 IngressClass，集群里必须真有一条。
///
/// 声明的那个名字从**渲染产物**里读，不在这里另抄一份常量——同一份事实两处声明会
/// 各自漂，而这条门只在「清单说的」与「集群有的」对不上时才有话说。两个投递路径
/// 交付的是同一份声明（apply 读渲染目录、helm 读同一 profile 的 values），而渲染目录
/// 由 chart/profile 在读取时生成，两者同源；CI 的 deploy parity 再判静态清单没有偏离
/// 这份生成结果。
///
/// 为什么必须报错而不是警告：声明了集群没有的 class，ingress 就没有任何控制器认领
/// ——对象照样 apply 成功、Pod 照样 Running、`kubectl get ingress` 也照样打得出来，
/// 只有集群外的请求全变成 404。这条路上没有任何一个环节会响（实测过一次：前门 404
/// 了很久，直到有人从集群外 curl 才发现）。缺失要在这里响，不是在使用现场响。
async fn ensure_ingress_class_serves(profile: Profile) -> Result<()> {
    let Some(declared) = declared_ingress_class(&rendered_manifest_dir(profile))? else {
        // 这份清单里没有 Ingress（ingress.enabled=false）：没有前门可校验。
        return Ok(());
    };
    let present = cluster_ingress_classes().await?;
    if present.iter().any(|c| c == &declared) {
        info!(ingress_class = %declared, "前门校验：集群认领这条 IngressClass");
        return Ok(());
    }
    bail!(
        "清单里的 ingress 声明 IngressClass `{declared}`，但集群里没有这一条（现有：{}）。\
         这条 ingress 不会有控制器认领，集群外的请求全是 404，而集群内一切读数正常。\
         两条路：装承担这个 class 的 ingress 控制器；或改用集群已有的那条——K3s 自带 \
         traefik 并把它标成默认（`kubectl get ingressclass` 看名字），此时把 chart 的 \
         `ingress.className` 改成它再跑 deploy/scripts/render-deploy.sh。",
        if present.is_empty() {
            "一条都没有".to_string()
        } else {
            present.join(", ")
        }
    );
}

/// 渲染产物里第一个 Ingress 对象声明的 IngressClass；清单里没有 Ingress 时为 `None`。
///
/// 按内容找而不是按文件名找：渲染产物与 deploy/k3s 静态清单用两套命名，文件名不是
/// 判据面。路径（`spec.ingressClassName`）不存在也返回 `None`——省略这个字段时
/// 集群用默认 class，那条路不归本门管。
fn declared_ingress_class(dir: &Path) -> Result<Option<String>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        for doc in serde_yaml::Deserializer::from_str(&text) {
            let Ok(value) = serde_yaml::Value::deserialize(doc) else {
                continue;
            };
            if value.get("kind").and_then(|k| k.as_str()) != Some("Ingress") {
                continue;
            }
            if let Some(class) = value
                .get("spec")
                .and_then(|s| s.get("ingressClassName"))
                .and_then(|c| c.as_str())
            {
                return Ok(Some(class.to_string()));
            }
        }
    }
    Ok(None)
}

/// 集群里现有的 IngressClass 名字。读不到即报错：「探针没跑成」与「集群里一条都没有」
/// 在判据里必须是两个答案，否则 API 不可达会被读成「集群没有这条 class」。
async fn cluster_ingress_classes() -> Result<Vec<String>> {
    let out = Command::new("kubectl")
        .args([
            "get",
            "ingressclass",
            "-o",
            "jsonpath={.items[*].metadata.name}",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .context("探测集群 IngressClass：kubectl 不可用")?;
    if !out.status.success() {
        bail!(
            "读集群 IngressClass 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .map(str::to_string)
        .collect())
}

/// 探测部署 profile：发行版（K3s / 标准 K8s）× 节点数（单 / 多）。
async fn detect_profile() -> Result<Profile> {
    let nodes = probe_nodes().await;
    let is_k3s = probe_is_k3s().await;
    let profile = if is_k3s {
        if nodes > 1 {
            Profile::K3sMulti
        } else {
            Profile::K3sSingle
        }
    } else {
        ensure_default_storage_class().await?;
        Profile::K8sStandard
    };
    info!(
        "环境探测: {} 发行版 / {} 节点 → {} profile",
        if is_k3s { "K3s" } else { "标准 K8s" },
        nodes,
        profile.dir_name()
    );
    Ok(profile)
}

/// 受限网络（CN）模式：由 bootstrap.sh 探测后通过 COGNEVA_CN_MIRROR 传入。
fn cn_mirror() -> bool {
    std::env::var("COGNEVA_CN_MIRROR").ok().as_deref() == Some("1")
}

/// Which upstream to clone from: measured, not assumed. Both public mirrors are
/// asked with a bounded `git ls-remote`; the faster one wins, a single answer
/// wins by default, and only when neither answers does the CN flag decide.
/// This is the one measurement the landing path and the bare-repo seed share.
fn choose_git_mirror(
    gitee: Option<std::time::Duration>,
    github: Option<std::time::Duration>,
    cn: bool,
) -> &'static str {
    match (gitee, github) {
        (Some(g), Some(h)) if g <= h => GIT_MIRROR_GITEE,
        (Some(_), Some(_)) => GIT_MIRROR_GITHUB,
        (Some(_), None) => GIT_MIRROR_GITEE,
        (None, Some(_)) => GIT_MIRROR_GITHUB,
        (None, None) => {
            if cn {
                GIT_MIRROR_GITEE
            } else {
                GIT_MIRROR_GITHUB
            }
        }
    }
}

/// One bounded `git ls-remote`; `None` means it did not answer in time.
async fn git_mirror_latency(url: &str) -> Option<std::time::Duration> {
    // cap: fixed — 测速的判死窗。选路的输入是「谁在一次往返里更快」，不是「谁
    // 最终会回」；超过这个窗的镜像在一次比较里没有可比的答案，等于没有应答
    // （两家都没有应答时才回落到 CN 标志）。它不是容量读数，与传输本身无关。
    // wall: 等=一次 `git ls-remote` 往返的答案 / 等不到=这家记为没有应答、不参与选路 / 续跑=能，下一个进程（或下一次部署）重新测
    const PROBE: std::time::Duration = std::time::Duration::from_secs(10);
    let started = std::time::Instant::now();
    let output = tokio::time::timeout(
        PROBE,
        tokio::process::Command::new("git")
            .args(["ls-remote", url, "HEAD"])
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    output.status.success().then(|| started.elapsed())
}

/// The measured upstream, as a URL. Callers that need the word (`gitee` /
/// `github`) map it through [`git_mirror_word`].
async fn preferred_git_mirror() -> &'static str {
    let (gitee, github) = tokio::join!(
        git_mirror_latency(GIT_MIRROR_GITEE),
        git_mirror_latency(GIT_MIRROR_GITHUB)
    );
    choose_git_mirror(gitee, github, cn_mirror())
}

fn git_mirror_word(url: &str) -> &'static str {
    if url == GIT_MIRROR_GITEE {
        "gitee"
    } else {
        "github"
    }
}

// ---------- CN 镜像多候选自动选择 ----------
// 每个环节给多家候选，按顺序探活（5s 超时），第一家能用的胜出；
// 全部不可达时回退第一个候选（不低于过去写死单镜像的行为，
// 后续下载层的重试机制仍会兜底）。探活与候选选用的实现都在 download 模块，
// 与其它出网动作共用同一份超时纪律。

/// docker.io 镜像站候选（CN 模式）。
const DOCKER_MIRROR_CANDIDATES: &[&str] = &[
    "docker.m.daocloud.io",
    "docker.1ms.run",
    "docker.1panel.live",
    "hub.rat.dev",
];

/// registry.k8s.io 镜像站候选。只镜像 docker.io 覆盖不到它，而
/// kube-prometheus-stack 的 kube-state-metrics 正在这个 registry 上：
/// 受限网络里 chart 会卡在它的 ImagePullBackOff 直到 --wait 超时。
const K8S_IO_MIRROR_CANDIDATES: &[&str] =
    &["k8s-gcr.m.daocloud.io", "m.daocloud.io/registry.k8s.io"];

/// quay.io 镜像站候选。prometheus-operator 等控制面镜像在这个 registry 上。
const QUAY_IO_MIRROR_CANDIDATES: &[&str] = &["quay.m.daocloud.io", "quay.nju.edu.cn"];

static DOCKER_MIRROR: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

/// 选定 docker.io 镜像站（全进程一次探测，后续复用结果）。
async fn docker_mirror_host() -> &'static str {
    DOCKER_MIRROR
        .get_or_init(|| async {
            for host in DOCKER_MIRROR_CANDIDATES {
                if probe_alive(&format!("https://{host}/v2/"), download::PROBE).await {
                    info!("docker.io 镜像站选定: {host}");
                    return host.to_string();
                }
                warn!("docker 镜像站不可达，换下一个: {host}");
            }
            DOCKER_MIRROR_CANDIDATES[0].to_string()
        })
        .await
}

/// K3s containerd registries.yaml：endpoint 全列，containerd 自己按序回退，
/// 无需探活；全部 endpoint 失败后 containerd 还会回源原 registry 直连。
///
/// 三个 registry 都要覆盖，不是只镜像 docker.io：系统镜像与 chart 依赖分别落在
/// registry.k8s.io 和 quay.io 上，漏掉哪个都会在受限网络里卡住 pull。
fn k3s_registries_yaml() -> String {
    let mut s = String::from("mirrors:\n");
    for (registry, candidates) in [
        ("docker.io", DOCKER_MIRROR_CANDIDATES),
        ("registry.k8s.io", K8S_IO_MIRROR_CANDIDATES),
        ("quay.io", QUAY_IO_MIRROR_CANDIDATES),
    ] {
        s.push_str(&format!("  {registry}:\n    endpoint:\n"));
        for h in candidates {
            s.push_str(&format!("      - \"https://{h}\"\n"));
        }
    }
    s
}

/// 受限网络下为 buildah 配置 docker.io 镜像（Docker Hub 被墙，基础镜像拉取必挂）。
/// 多家候选全列进 [[registry.mirror]]，buildah 按序自动回退。
async fn ensure_buildah_mirror() -> Result<()> {
    if !cn_mirror() {
        return Ok(());
    }
    let dir = Path::new("/etc/containers/registries.conf.d");
    std::fs::create_dir_all(dir)?;
    let mut conf = String::from(
        "unqualified-search-registries = [\"docker.io\"]\n\
         [[registry]]\n\
         prefix = \"docker.io\"\n\
         location = \"docker.io\"\n",
    );
    for h in DOCKER_MIRROR_CANDIDATES {
        conf.push_str(&format!("\n[[registry.mirror]]\nlocation = \"{h}\"\n"));
    }
    std::fs::write(dir.join("cn-mirror.conf"), conf)?;
    info!("已配置 buildah docker.io 镜像站候选");
    Ok(())
}

/// 运行时镜像供给：镜像先进入节点 containerd（localhost/cogneva:local），随后由
/// seed_cluster_registry 播种进集群内 registry——工作负载清单统一 pin
/// localhost:30500/cogneva:local，不直接引用节点本地镜像名。
/// 优先从 GitHub/Gitee release 下载预构建镜像（sha256 校验），失败回退源码构建
/// （空白机全量 Rust release 构建需 1-3 小时，预构建下载仅需数分钟）。
/// 仅 K3s 单节点走本机 `k3s ctr import` 快路径；K3s 多节点与 kubespray 标准
/// K8s（单/多节点）都没有"本机即唯一节点"的前提，统一经镜像分发器 DaemonSet
/// 逐节点导入宿主 containerd（分发器自动探测 ctr 二进制与 containerd socket）。
async fn ensure_runtime_image(distro: Distro, multi: bool, namespace: &str) -> Result<()> {
    const IMAGE: &str = "localhost/cogneva:local";
    let local_fast_path = matches!(distro, Distro::K3s) && !multi;
    if !local_fast_path {
        return distribute_image_to_nodes(IMAGE, namespace).await;
    }
    let present = Command::new("k3s")
        .args(["ctr", "-n", "k8s.io", "images", "ls", "-q"])
        .stdin(Stdio::null())
        .output()
        .await
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l == IMAGE)
        })
        .unwrap_or(false);
    if present {
        info!("运行时镜像已存在于集群: {IMAGE}");
        return Ok(());
    }
    match try_import_prebuilt(IMAGE).await {
        Ok(()) => {
            info!("预构建镜像已导入集群: {IMAGE}");
            return Ok(());
        }
        Err(e) => warn!("预构建镜像不可用（{e:#}），回退源码构建"),
    }
    build_runtime_image_from_source(IMAGE).await
}

/// 逐卷下载 {url}.part-aa/.part-ab... 并拼接为 tar。首卷不存在说明该
/// release 没有分卷，返回 Err 让上层走源码构建回退；中间卷缺失视为损坏。
async fn download_parts(url: &str, workdir: &Path, tar: &str) -> Result<()> {
    let mut out = std::fs::File::create(tar)?;
    for i in 0..usize::MAX {
        let suffix = format!(
            "{}{}",
            (b'a' + (i / 26) as u8) as char,
            (b'a' + (i % 26) as u8) as char
        );
        let part = workdir.join(format!("part-{suffix}"));
        let got = curl_to_file(&format!("{url}.part-{suffix}"), &part, LARGE).await;
        let part = part.to_string_lossy().into_owned();
        match got {
            Ok(()) => {
                info!("分卷 part-{suffix} 下载完成");
                let data = std::fs::read(&part)?;
                std::io::Write::write_all(&mut out, &data)?;
                cog_core::ignore_lost!(std::fs::remove_file(&part));
            }
            Err(e) if i == 0 => bail!("首卷 part-aa 不存在，该 release 无分卷（{e}）"),
            Err(_) => break,
        }
    }
    use std::io::Seek;
    if out.stream_position()? == 0 {
        bail!("分卷下载结果为空");
    }
    Ok(())
}

/// 下载预构建镜像 tar.gz 并做 sha256 校验。返回（工作目录，tar 路径），
/// 工作目录由调用方负责清理。任何失败（无 release、网络、sha 不匹配）返回 Err。
async fn fetch_prebuilt_tar() -> Result<(PathBuf, String)> {
    let version = env!("CARGO_PKG_VERSION");
    let arch = std::env::consts::ARCH;
    let name = format!("cogneva-image-v{version}-linux-{arch}.tar.gz");
    let (url, expect_sha) = match std::env::var("COGNEVA_IMAGE_URL") {
        Ok(u) => (u, std::env::var("COGNEVA_IMAGE_SHA256").ok()),
        Err(_) => {
            let base = if cn_mirror() {
                format!("https://gitee.com/hcipengm/cogneva/releases/download/v{version}")
            } else {
                format!("https://github.com/hcipengm/cogneva/releases/download/v{version}")
            };
            let sha_body = download_string(&format!("{base}/{name}.sha256")).await?;
            let sha = sha_body
                .split_whitespace()
                .next()
                .context("sha256 文件格式异常")?
                .to_string();
            (format!("{base}/{name}"), Some(sha))
        }
    };
    let expect_sha =
        expect_sha.context("缺少预期 sha256（COGNEVA_IMAGE_SHA256 或 release .sha256 文件）")?;

    let workdir = make_workdir("prebuilt")?;
    let fetch = async {
        let tar_path = workdir.join(&name);
        let tar = tar_path.to_string_lossy().into_owned();
        info!("下载预构建镜像 {url} ...");
        let direct = curl_to_file(&url, &tar_path, LARGE).await;
        if let Err(e) = direct {
            // Gitee 附件单文件限 100MB，镜像包超限时按 .part-aa/.part-ab...
            // 分卷发布；整包 404 时回退逐卷下载再拼接
            info!("整包下载失败（{e}），尝试分卷下载...");
            download_parts(&url, &workdir, &tar).await?;
        }
        let actual_sha = sha256_file(&tar).await?;
        if !actual_sha.eq_ignore_ascii_case(&expect_sha) {
            bail!("sha256 不匹配（期望 {expect_sha}，实际 {actual_sha}）");
        }
        info!("sha256 校验通过");
        Ok(tar)
    }
    .await;
    match fetch {
        Ok(tar) => Ok((workdir, tar)),
        Err(e) => {
            cog_core::ignore_lost!(std::fs::remove_dir_all(&workdir));
            Err(e)
        }
    }
}

/// K3s 路径：下载预构建镜像并导入本机 containerd。
async fn try_import_prebuilt(image: &str) -> Result<()> {
    let (workdir, tar) = fetch_prebuilt_tar().await?;
    let result = async {
        info!("导入 K3s containerd...");
        // containerd import 原生识别 gzip 压缩 tar
        run("k3s", &["ctr", "-n", "k8s.io", "images", "import", &tar]).await?;
        // 确认导入后清单引用的标签存在
        let present = Command::new("k3s")
            .args(["ctr", "-n", "k8s.io", "images", "ls", "-q"])
            .stdin(Stdio::null())
            .output()
            .await
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l == image)
            })
            .unwrap_or(false);
        if !present {
            bail!("导入后集群中不存在标签 {image}（release 包内标签不符）");
        }
        // 补不可变版本 tag：归档内只有浮动签 :local，版本 tag 供追溯与
        // 按版本引用（ManagementPlan 同步等路径）。失败不致命，:local 已就绪。
        let versioned = format!("localhost/cogneva:{}", env!("CARGO_PKG_VERSION"));
        if let Err(e) = run(
            "k3s",
            &["ctr", "-n", "k8s.io", "images", "tag", image, &versioned],
        )
        .await
        {
            warn!("版本标签 {versioned} 打标失败（不影响 :local 部署）: {e:#}");
        }
        Ok(())
    }
    .await;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&workdir));
    result
}

/// K3s 多节点镜像供给：本机导入只覆盖单节点，多节点必须让每个节点的
/// containerd 都拥有镜像。分发器模式：集群内起临时 HTTP 服务承载 tar.gz，
/// DaemonSet 在每节点用宿主 ctr 二进制导入宿主 containerd，全部就绪后清理。
/// COGNEVA_IMAGE_REGISTRY 已配置 = 生产仓库供给，直接跳过（清单镜像引用
/// 由运维自行对齐，见 deploy/k8s/README.md）。
async fn distribute_image_to_nodes(image: &str, namespace: &str) -> Result<()> {
    if std::env::var("COGNEVA_IMAGE_REGISTRY").is_ok() {
        info!("COGNEVA_IMAGE_REGISTRY 已配置，假定生产仓库供给，跳过逐节点分发");
        return Ok(());
    }
    let (workdir, tar) = match fetch_prebuilt_tar().await {
        Ok(v) => v,
        Err(e) => {
            warn!("预构建镜像不可用（{e:#}），回退本机源码构建后分发");
            build_image_locally(image).await?;
            export_image_tar(image).await?
        }
    };
    let result = distribute_via_daemonset(&tar, namespace).await;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&workdir));
    result?;
    info!("镜像已分发到全部节点: {image}");
    Ok(())
}

/// 起镜像服务 Deployment → kubectl cp 注入 tar → DaemonSet 逐节点导入 → 清理。
async fn distribute_via_daemonset(tar: &str, namespace: &str) -> Result<()> {
    let manifest = render_distributor_manifest(namespace).await?;
    let mdir = make_workdir("distributor")?;
    let mpath = mdir.join("image-distributor.yaml");
    std::fs::write(&mpath, &manifest)?;
    let mstr = mpath.to_string_lossy().into_owned();

    let run_result = async {
        // 命名空间可能尚不存在（K3s 多节点分支在 deploy_manifests 之前执行）
        run(
            "sh",
            &[
                "-c",
                &format!(
                    "kubectl create namespace {namespace} --dry-run=client -o yaml | kubectl apply -f -"
                ),
            ],
        )
        .await?;
        run("kubectl", &["apply", "-f", &mstr]).await?;
        info!("注入镜像包到分发服务 Pod...");
        // 镜像服务是 Deployment（裸 Pod 被驱逐后无控制器重建，2026-09-14 实证
        // 导致分发器永久 CrashLoop）；等它自己说齐了再按 label 解析当前 Pod 名
        // 再 cp。空白机首拉 busybox 镜像（经镜像站）可能远超十分钟，所以这里没有
        // 钟：过了申报点只说一句，收尾只认对象自己说齐、或平台自己判它停。
        wait_workload_ready(
            namespace,
            "deployment",
            cog_core::topology::IMAGE_SERVER,
            IMAGE_SERVER_DECLARED,
            "image server",
        )
        .await?;
        let cp_cmd = format!(
            "POD=$(kubectl -n {namespace} get pod -l app={server} \
             -o jsonpath='{{.items[0].metadata.name}}') && \
             kubectl -n {namespace} cp '{tar}' \"$POD\":/share/image.tar.gz",
            server = cog_core::topology::IMAGE_SERVER
        );
        run("sh", &["-c", &cp_cmd]).await?;
        info!("触发/重发分发（rollout restart 保证重跑时重新导入）...");
        run(
            "kubectl",
            &[
                "-n",
                namespace,
                "rollout",
                "restart",
                &format!("daemonset/{}", cog_core::topology::IMAGE_DISTRIBUTOR),
            ],
        )
        .await?;
        info!("等待全部分发节点完成导入（DaemonSet rollout）...");
        wait_workload_ready(
            namespace,
            "daemonset",
            cog_core::topology::IMAGE_DISTRIBUTOR,
            IMAGE_DISTRIBUTOR_DECLARED,
            "image distributor",
        )
        .await
        .context(
            "镜像分发未完成：请检查节点 containerd socket 路径与 ctr 二进制（详见 deploy/k8s/README.md）",
        )?;
        Ok(())
    }
    .await;

    // 分发器常设保留（增量升级复用：注入新 tar + rollout restart 即可，
    // 见 deploy/scripts/distribute-image.sh）；失败时也保留现场便于排查
    cog_core::ignore_lost!(std::fs::remove_dir_all(&mdir));
    run_result
}

/// 渲染镜像分发器清单（busybox 镜像名按网络模式替换后写出）。
async fn render_distributor_manifest(namespace: &str) -> Result<String> {
    let template = include_str!("../../../deploy/k8s/image-distributor.yaml");
    let busybox = if cn_mirror() {
        format!("{}/library/busybox:latest", docker_mirror_host().await)
    } else {
        "docker.io/library/busybox:latest".to_string()
    };
    Ok(template
        .replace("__BUSYBOX_IMAGE__", &busybox)
        .replace("__NAMESPACE__", namespace)
        .replace("__IMAGE_TAG__", env!("CARGO_PKG_VERSION")))
}

/// 这套部署声明的命名空间，读自 chart 的 `global.namespace`。
///
/// 代码不抄这个名字。抄下来的那一份写在今天是对的，因为 `values.yaml` 里现在是
/// `cogneva`；但它会动——运维把 `global.namespace` 改了、重新渲染之后，清单里的
/// 对象会全部搬进新名字，而代码里每一处 `-n cogneva` 仍然去旧的名字里建、等、删、
/// 读。这些命令没有一条会因为"走错了命名空间"报错：`get` 在空的命名空间里读到空集，
/// `delete` 报 not found 之后照样退出 0，`create namespace` 甚至会顺手把旧名字重新
/// 建出来。所以名字从声明里读，而且只读这一处。
///
/// 读 chart 而不是渲染产物，是因为这一步要在集群存在之前就能跑：管理计划在装机
/// 之前生成，那时没有节点可供 `detect_profile` 判断 profile。chart 是拓扑的权威源，
/// 渲染产物由它生成；两者是否一致由 `namespace_tests` 对着三份渲染清单逐个核对，
/// 不靠这里"应该一样"的假设。
fn declared_namespace() -> Result<String> {
    declared_namespace_in(&repo_root())
}

fn declared_namespace_in(root: &Path) -> Result<String> {
    let values = root.join(CHART_VALUES_FILE);
    let text = std::fs::read_to_string(&values)
        .with_context(|| format!("读取 {} 失败", values.display()))?;
    let parsed: serde_json::Value = serde_yaml::from_str(&text)
        .with_context(|| format!("{} 不是可读的 YAML", values.display()))?;
    let name = parsed
        .pointer("/global/namespace")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| {
            format!(
                "{} 没有声明 `global.namespace`：引导器不猜一个命名空间往下走",
                values.display()
            )
        })?;
    Ok(name.to_string())
}

/// 清单文本里那个 Namespace 对象的名字。
///
/// 坏文档整体失败而不是跳过，理由同 `rendered_object_ids`：`serde_yaml` 出错时交回
/// 的迭代项不推进游标，一次 `continue` 就是永不返回的循环。
#[cfg(test)]
fn namespace_declared_in(text: &str) -> Result<Option<String>> {
    for doc in serde_yaml::Deserializer::from_str(text) {
        let doc =
            serde_yaml::Value::deserialize(doc).with_context(|| "清单里有读不出来的 YAML 文档")?;
        let desired = serde_json::to_value(&doc)
            .with_context(|| "清单文档无法表达成 JSON（如非字符串键）")?;
        if desired.get("kind").and_then(|v| v.as_str()) != Some("Namespace") {
            continue;
        }
        let name = desired
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .with_context(|| "Namespace 对象没有 metadata.name")?;
        return Ok(Some(name.to_string()));
    }
    Ok(None)
}

/// 一只 Service 上某个具名端口的字段，读自清单刚 apply 出来的那只对象。
///
/// 端口名取名字而不取第一个：同一个 Service 上挂着好几个端口，序号是排版，名字
/// 才是声明。`field` 是 `nodePort` 或 `port`——读哪个由调用方决定，怎么读只有一份。
async fn declared_service_port(
    namespace: &str,
    service: &str,
    port_name: &str,
    field: &str,
) -> Result<u16> {
    let selector = format!("jsonpath={{.spec.ports[?(@.name==\"{port_name}\")].{field}}}");
    let out = Command::new("kubectl")
        .args(["-n", namespace, "get", "svc", service, "-o", &selector])
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("无法执行 kubectl get svc {service}"))?;
    if !out.status.success() {
        bail!(
            "读不到 Service {service}（kubectl 退出码 {:?}）：{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let what = format!("Service {service} 的 `{port_name}` 端口的 {field}");
    parse_declared_port(&String::from_utf8_lossy(&out.stdout), &what)
}

/// 把那条读数判成一个端口，或者带着它读到的原样报错。
///
/// 空串是「Service 在、那个端口却没有这个字段」，与「读不到 Service」是两回事，
/// 但两者都必须响：给一个默认端口，调用方就送进一个没人拨的地址，而它自己会报成功。
fn parse_declared_port(reading: &str, what: &str) -> Result<u16> {
    let text = reading.trim();
    let port: u16 = text.parse().with_context(|| {
        format!(
            "{what}没读出来（读到 {text:?}）：清单里这个 Service 不是那个形态，或者对应的 \
             values 没渲染进它；这一路不能猜一个数往下走"
        )
    })?;
    if port == 0 {
        bail!("{what}读成 0（读到 {text:?}）：这不是一个能拨的端口");
    }
    Ok(port)
}

/// 把基镜像 localhost/cogneva:local 播种进集群内 registry：四部署清单统一
/// pin localhost:30500/cogneva:local，自进化金丝雀/mainline overlay 也 FROM
/// 该基镜像，缺失则工作负载只能 ImagePullBackOff。经宿主 containerd 客户端
/// 直推 NodePort（localhost http 免 TLS，多节点每节点都通）。
/// 失败是硬失败：清单 pin 已在 registry，播种不成功四部署拉不到镜像；
/// 收尾只认两件事（推成功了，或 registry 进程自己说它起不来），没有次数上限。
async fn seed_cluster_registry(namespace: &str) -> Result<()> {
    // k3s 是多调用二进制（argv0=ctr），标准 containerd 直接用 ctr。
    let (program, ctr_prefix): (&str, &[&str]) = if command_exists("k3s").await {
        ("k3s", &["ctr"][..])
    } else {
        ("ctr", &[][..])
    };
    // 节点端口是部署面的事实，从清单刚建出来的那个 Service 上读，不在这里再抄一份：
    // 抄下来的数写在今天是对的，chart 改了 `clusterRegistry.nodePort` 之后就把基镜像
    // 推进一个没人听的端口，而四部署 pin 的还是清单里那个新数——播种报成功、Pod 一直
    // ImagePullBackOff。读的是 kubelet 将要拨的同一个 Service，两处不可能分开。
    let node_port = declared_service_port(
        namespace,
        cog_core::topology::REGISTRY,
        "registry",
        "nodePort",
    )
    .await?;
    let remote = format!("localhost:{node_port}/cogneva:local");
    // 播种排在「等 Deployment 整体就绪」之前，顺序不是风格问题：这个 Deployment
    // 里的 volume-walker 边车 pin 的正是本函数要播种的那个镜像，它拉得到镜像的
    // 前提就是播种成功。先等 Deployment 就绪等于「等边车拉到镜像 = 等自己」，
    // 2026-11-19 真机上就这么停住过。registry 容器本身（不是整个 Pod）起来就够
    // 播种了，所以等的是「推成功」，不是「Deployment available」。
    let seeded = wait_for_evidence(
        "集群内 registry 播种",
        "bootstrap:registry-seed",
        REGISTRY_SEED_RETRY_INTERVAL,
        RegistrySeed {
            namespace: namespace.to_string(),
            program: program.to_string(),
            prefix: ctr_prefix.iter().map(|s| s.to_string()).collect(),
            remote: remote.clone(),
        },
    )
    .await
    .with_context(|| {
        format!(
            "四部署 pin {remote}，可在节点上手动执行 \
             ctr -n k8s.io images push --plain-http {remote} localhost/cogneva:local \
             后重跑引导器"
        )
    })?;
    let _ = seeded;
    info!("集群内 registry 已播种基镜像 {remote}");
    // This wait asks "has this machine got round to it yet", not "is the
    // registry broken": the registry Pod may not even have its image pulled yet.
    // The wait ends when the object says it is whole, or when the platform
    // declares it stalled.
    if let Err(e) = wait_workload_ready(
        namespace,
        "deployment",
        cog_core::topology::REGISTRY,
        REGISTRY_DECLARED,
        "cluster registry",
    )
    .await
    {
        // Print what was on the machine when the wait ended. Without it the log
        // says only "not ready" -- the same words whether the registry is
        // crash-looping or still pulling.
        cog_core::ignore_lost!(
            run("kubectl", &["-n", namespace, "get", "pods", "-o", "wide"]).await
        );
        return Err(e).context("集群内 registry 未就绪（上面是判定那一刻的 Pod 现场）");
    }
    Ok(())
}

/// 播种探针：一拍是一次 `ctr images push`。
///
/// 收尾只认两种直接证据：推成功了；或者 registry 进程自己说它起不来（registry
/// 容器 CrashLoopBackOff / 上次以非零码退出）——那之后每一拍都是推给一个不会
/// 听的进程。连不上不构成收尾：registry 刚被调度起来、端口还没开时的报错，与
/// 真坏时一字不差，区分它们的是 Pod 里的那份状态，不是这次推的失败。
struct RegistrySeed {
    namespace: String,
    program: String,
    prefix: Vec<String>,
    remote: String,
}

impl cog_core::declared_wall::SettleProbe for RegistrySeed {
    type State = String;

    async fn step(&mut self) -> Result<Step<Self::State>, String> {
        let mut args: Vec<String> = self.prefix.clone();
        for arg in [
            "-n",
            "k8s.io",
            "images",
            "push",
            "--plain-http",
            self.remote.as_str(),
            "localhost/cogneva:local",
        ] {
            args.push(arg.to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = Command::new(&self.program)
            .args(&refs)
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("无法执行 {}: {e}", self.program))?;
        if out.status.success() {
            return Ok(Step::Done(String::new()));
        }
        let reason = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if let Some(verdict) = registry_process_failed(&self.namespace).await {
            return Ok(Step::Failed(format!(
                "{reason}；registry 自己说：{verdict}"
            )));
        }
        Ok(Step::Moving(reason))
    }
}

/// registry 容器自己有没有说它起不来。读不到（这一拍看不清）不算它说失败。
async fn registry_process_failed(namespace: &str) -> Option<String> {
    // 选择器按 cog-core 的声明拼，不在这里重写对象键：键写错一个字符时选择器只
    // 匹配不到东西，返回空名单、退出码 0，读出来与「registry 没有报错」同形。
    let selector = format!(
        "{}={},{}={}",
        cog_core::topology::LABEL_NAME,
        cog_core::topology::WORKLOAD_NAME,
        cog_core::topology::LABEL_COMPONENT,
        cog_core::topology::COMPONENT_REGISTRY
    );
    let out = Command::new("kubectl")
        .args([
            "-n",
            namespace,
            "get",
            "pods",
            "-l",
            selector.as_str(),
            "-o",
            "jsonpath={range .items[*].status.containerStatuses[?(@.name=='registry')]}\
             {.state.waiting.reason}|{.lastState.terminated.exitCode}{\"\\n\"}{end}",
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let (waiting, exit) = line.split_once('|').unwrap_or((line, ""));
        if waiting.trim() == "CrashLoopBackOff" {
            return Some("registry 容器在 CrashLoopBackOff".to_string());
        }
        if exit
            .trim()
            .parse::<i32>()
            .map(|code| code != 0)
            .unwrap_or(false)
        {
            return Some(format!("registry 容器上次以退出码 {} 退出", exit.trim()));
        }
    }
    None
}

/// registry 播种发生在清单 apply 之后：四部署首轮拉取 :local 时镜像可能还没进
/// registry，kubelet 已进入 ImagePullBackOff 退避（最长数分钟）。播种成功后
/// 删除卡在镜像拉取失败状态的 Pod，让 ReplicaSet 立即重建并同步拉取，不等退避。
async fn kick_image_pull_pending(namespace: &str) -> Result<()> {
    let output = Command::new("kubectl")
        .args(["-n", namespace, "get", "pods", "-o", "json"])
        .output()
        .await?;
    if !output.status.success() {
        warn!("查询 Pod 列表失败，跳过拉取失败 Pod 清理");
        return Ok(());
    }
    let body: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let pending: Vec<String> = body
        .get("items")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|p| {
                    let name = p.pointer("/metadata/name")?.as_str()?;
                    let stuck = p
                        .pointer("/status/containerStatuses")
                        .and_then(|v| v.as_array())
                        .is_some_and(|statuses| {
                            statuses.iter().any(|cs| {
                                matches!(
                                    cs.pointer("/state/waiting/reason").and_then(|r| r.as_str()),
                                    Some("ImagePullBackOff" | "ErrImagePull" | "InvalidImageName")
                                )
                            })
                        })
                        || p.pointer("/status/initContainerStatuses")
                            .and_then(|v| v.as_array())
                            .is_some_and(|statuses| {
                                statuses.iter().any(|cs| {
                                    matches!(
                                        cs.pointer("/state/waiting/reason")
                                            .and_then(|r| r.as_str()),
                                        Some(
                                            "ImagePullBackOff"
                                                | "ErrImagePull"
                                                | "InvalidImageName"
                                        )
                                    )
                                })
                            });
                    stuck.then_some(name.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    if pending.is_empty() {
        return Ok(());
    }
    for pod in &pending {
        info!("registry 已播种，删除卡在镜像拉取的 Pod {pod} 触发立即重拉");
        let _ = Command::new("kubectl")
            .args(["-n", namespace, "delete", "pod", pod, "--ignore-not-found"])
            .status()
            .await;
    }
    Ok(())
}

/// 取小文本（校验文件等）。走 curl 而不是 reqwest 裸调：reqwest 的默认客户端
/// **既没有总超时也没有连接超时**，一个不响应的地址能让它无限期挂着，而这条路径
/// 是取 `.sha256`，正好在防火墙最可能拦的位置上。
async fn download_string(url: &str) -> Result<String> {
    curl_to_string(url, MANDATORY).await
}

async fn sha256_file(path: &str) -> Result<String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .await
        .context("无法执行 sha256sum")?;
    if !out.status.success() {
        bail!("sha256sum 退出码 {:?}", out.status.code());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .next()
        .map(|s| s.to_string())
        .context("sha256sum 输出为空")
}

/// 按物理内存给 cargo 并行度：≤6G 返回 Some(2)，更大内存返回 None（按核数自动）。
fn cargo_jobs_for_memory() -> Option<usize> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = cogneva_bootstrap::mem_total_kb(&meminfo)?;
    (kb / 1024 / 1024 <= 6).then_some(2)
}

/// 镜像源码构建回退需要完整源码树（Dockerfile + 构建上下文）。预编译引导器
/// 解包出的 repo_root 只有部署资产，按"本机进化 bare 仓库 → 上游克隆"顺序取
/// 源码：单节点的 bare 仓库已从上游完整 clone（含全部历史），本地克隆秒级
/// 完成且不耗外网；多节点（git-remote 走集群卷）或 bare 缺失时直接克隆上游。
async fn ensure_source_tree() -> Result<PathBuf> {
    let root = repo_root();
    if root.join("Dockerfile").is_file() {
        return Ok(root);
    }
    let dir = make_workdir("src")?;
    let bare = git_remote_dir();
    let upstream = if cn_mirror() {
        [GIT_MIRROR_GITEE, GIT_MIRROR_GITHUB]
    } else {
        [GIT_MIRROR_GITHUB, GIT_MIRROR_GITEE]
    };
    let mut attempts: Vec<Vec<&str>> = Vec::new();
    if bare.join("HEAD").exists() {
        attempts.push(vec!["clone", bare.to_str().unwrap(), dir.to_str().unwrap()]);
    }
    for url in upstream {
        attempts.push(vec!["clone", "--depth", "1", url, dir.to_str().unwrap()]);
    }
    for args in &attempts {
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        match run("git", args).await {
            Ok(()) => {
                info!("镜像源码回退树已就绪: {}", dir.display());
                return Ok(dir);
            }
            Err(e) => warn!("源码获取失败（{e:#}），尝试下一来源"),
        }
    }
    bail!("无法获取镜像构建源码树（本地 bare 仓库与上游克隆均失败）");
}

/// 从源码 buildah 构建镜像到本机存储（首次需 1-3 小时）。
async fn build_image_locally(image: &str) -> Result<()> {
    let root = ensure_source_tree().await?;
    info!("从源码构建运行时镜像 {image}（首次需较长时间）...");
    // 同时打不可变版本 tag（:local 之外的追溯锚点，与 release 预构建流一致）
    let versioned = format!("localhost/cogneva:{}", env!("CARGO_PKG_VERSION"));
    // tarball 取码无 .git，revision 退化为 "source" 标识源码回退构建
    let revision = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "source".into());
    // The derived label is read from this source tree the same way the rev is,
    // and a failure to read it says the distance is unknown rather than inventing
    // one: the declared version alone covers dozens of commits, so reporting a
    // bare version number merges two code states into one name.
    // --dirty only works when describing the working tree (git fails outright
    // when given a commit-ish too), and a locally bootstrapped tree may well
    // carry uncommitted changes, which the label has to say.
    let version_id = std::process::Command::new("git")
        .args([
            "describe", "--tags", "--long", "--dirty", "--match", "v[0-9]*",
        ])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("v{}-unknown", env!("CARGO_PKG_VERSION")));
    let mut build_args: Vec<String> = vec![
        "build".into(),
        "-t".into(),
        image.into(),
        "-t".into(),
        versioned,
        "-f".into(),
        root.join("Dockerfile").to_string_lossy().into_owned(),
        "--build-arg".into(),
        format!("VERSION={}", env!("CARGO_PKG_VERSION")),
        "--build-arg".into(),
        format!("GIT_REVISION={revision}"),
        "--build-arg".into(),
        format!("VERSION_ID={version_id}"),
    ];
    if cn_mirror() {
        // 各环节多候选探活选择，单站故障自动换站
        let rustup_arch = match std::env::consts::ARCH {
            "aarch64" => "aarch64",
            _ => "x86_64",
        };
        let rustup = pick_alive(&[
            (
                "tuna",
                // TUNA 不托管 rustup-init.sh（404），探二进制路径
                &format!("https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup/dist/{rustup_arch}-unknown-linux-gnu/rustup-init"),
            ),
            (
                "ustc",
                &format!("https://mirrors.ustc.edu.cn/rust-static/rustup/dist/{rustup_arch}-unknown-linux-gnu/rustup-init"),
            ),
        ])
        .await;
        let (dist_server, update_root) = if rustup == "ustc" {
            (
                "https://mirrors.ustc.edu.cn/rust-static",
                "https://mirrors.ustc.edu.cn/rust-static/rustup",
            )
        } else {
            (
                "https://mirrors.tuna.tsinghua.edu.cn/rustup",
                "https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup",
            )
        };
        // crates 候选必须索引与文件都自托管：TUNA 稀疏索引的 dl 仍指向
        // static.crates.io，crate 文件直连国外会超时
        let crates_sparse = pick_alive(&[
            (
                "https://rsproxy.cn/index/",
                "https://rsproxy.cn/index/config.json",
            ),
            (
                "https://mirrors.ustc.edu.cn/crates.io-index/",
                "https://mirrors.ustc.edu.cn/crates.io-index/config.json",
            ),
        ])
        .await;
        let apt_host = pick_alive(&[
            (
                "mirrors.tuna.tsinghua.edu.cn",
                "https://mirrors.tuna.tsinghua.edu.cn/ubuntu/dists/noble/Release",
            ),
            (
                "mirrors.ustc.edu.cn",
                "https://mirrors.ustc.edu.cn/ubuntu/dists/noble/Release",
            ),
            (
                "mirrors.aliyun.com",
                "https://mirrors.aliyun.com/ubuntu/dists/noble/Release",
            ),
        ])
        .await;
        let npm_registry = pick_alive(&[
            (
                "https://registry.npmmirror.com",
                "https://registry.npmmirror.com/react",
            ),
            (
                "https://mirrors.cloud.tencent.com/npm",
                "https://mirrors.cloud.tencent.com/npm/react",
            ),
            (
                "https://repo.huaweicloud.com/repository/npm",
                "https://repo.huaweicloud.com/repository/npm/react",
            ),
        ])
        .await;
        build_args.extend([
            // TUNA/USTC 都不镜像按版本 channel，CN 模式工具链只能用 stable
            "--build-arg".into(),
            "RUST_TOOLCHAIN=stable".into(),
            "--build-arg".into(),
            format!("RUSTUP_DIST_SERVER={dist_server}"),
            "--build-arg".into(),
            format!("RUSTUP_UPDATE_ROOT={update_root}"),
            "--build-arg".into(),
            format!("CARGO_REGISTRY_SPARSE={crates_sparse}"),
            "--build-arg".into(),
            format!("APT_MIRROR_HOST={apt_host}"),
            "--build-arg".into(),
            format!("NPM_REGISTRY={npm_registry}"),
        ]);
    }
    // 低内存机器限制 cargo 并行度防 OOM（2-4G 空白机上 rustc 满核并行会爆内存）
    if let Some(jobs) = cargo_jobs_for_memory() {
        build_args.extend(["--build-arg".into(), format!("CARGO_BUILD_JOBS={jobs}")]);
    }
    build_args.push(root.to_string_lossy().into_owned());
    let status = Command::new("buildah")
        .args(&build_args)
        .stdin(Stdio::null())
        .status()
        .await
        .context("无法执行 buildah build")?;
    if !status.success() {
        bail!("运行时镜像构建失败（buildah 退出码 {:?}）", status.code());
    }
    Ok(())
}

/// 从本机 buildah 存储导出镜像为 tar.gz（供多节点分发）。返回（工作目录，tar 路径）。
async fn export_image_tar(image: &str) -> Result<(PathBuf, String)> {
    let workdir = make_workdir("image-export")?;
    let tar = workdir.join("image.tar.gz").to_string_lossy().into_owned();
    info!("导出镜像 {image} 为 tar.gz...");
    let result = run(
        "sh",
        &[
            "-c",
            &format!(
                "buildah push '{image}' 'docker-archive:/dev/stdout:{image}' | gzip -1 > '{tar}'"
            ),
        ],
    )
    .await;
    if let Err(e) = result {
        cog_core::ignore_lost!(std::fs::remove_dir_all(&workdir));
        return Err(e);
    }
    Ok((workdir, tar))
}

/// K3s 兜底路径：源码构建 + 导出 + 导入本机 containerd。
async fn build_runtime_image_from_source(image: &str) -> Result<()> {
    build_image_locally(image).await?;
    let (workdir, tar) = export_image_tar(image).await?;
    let result = run("k3s", &["ctr", "-n", "k8s.io", "images", "import", &tar]).await;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&workdir));
    result?;
    info!("运行时镜像已导入集群: {image}");
    Ok(())
}

/// 内部密钥（PostgreSQL/Redis/内部签名）安装时随机生成：预渲染产物不带
/// Secret（secrets.create=false，避免每次 apply 轮换密码），这里幂等执行
/// init-secrets 脚本，已存在的密钥（含带外写入的平台凭证）绝不覆盖。
async fn ensure_internal_secrets(namespace: &str) -> Result<()> {
    let script = repo_root().join("deploy/scripts/init-secrets.sh");
    if !script.is_file() {
        bail!("密钥初始化脚本缺失: {}", script.display());
    }
    let script = script.to_string_lossy().into_owned();
    info!("初始化内部密钥（幂等，已有值不覆盖）");
    // The script defaults `COGNEVA_NS` to a name of its own; telling it what this
    // deployment declares keeps the Secrets and the workloads they are mounted
    // into in the same namespace when an operator moves that knob.
    run_with_env("bash", &[script.as_str()], &[("COGNEVA_NS", namespace)]).await
}

/// 投递方式：预渲染清单 kubectl apply（引导链零 helm 依赖，命门链路最稳），
/// 或 helm upgrade --install（release 可被 ArgoCD 等 GitOps 工具链接管）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Apply,
    Helm,
}

/// 探测投递方式。规则按"既有管理状态优先、不中途换轨"设计：
/// - 已有同名 helm release 且**最新一版是 deployed** → helm upgrade（release
///   生命周期不能被 apply 接管）；
/// - 已有**任何** cogneva 管理对象，但没有一条被 helm 走通的 release（不存在，
///   或最新一版是 failed/pending/uninstalling）→ 保持 apply。release 对象的**存在**
///   只说明有人试过 helm，不说明这台归 helm 管：2026-10-19 一次升级失败留下的
///   failed release 至今还在，而对象一直由 apply 链在写；只看"存在"会让下一次
///   元启动把一台好好的 apply 集群翻到 helm 路径，chart 渲染的是 `:local` 浮动签，
///   翻转当场抹掉落地读数依赖的 `main-<rev>` tag，并立刻撞上字段所有权冲突；
/// - 绿地 + 复用的既有集群 → helm install（release 可被 GitOps 接管，获得升级
///   回滚管理）；本机没有 helm 就自动装（CN 走国内镜像，见 ensure_helm），
///   装不上才回落 apply；
/// - 元启动自建集群 → 预渲染清单 apply（命门链路零额外下载，最稳）。
async fn detect_delivery(cluster_existed: bool, namespace: &str) -> Delivery {
    let helm = command_exists("helm").await;
    if helm {
        match helm_release_status(namespace).await {
            Some(status) if release_authorizes_helm(Some(&status)) => {
                info!(
                    "投递探测: 检测到既有 helm release cogneva（{status}）→ helm upgrade（保持 release 管理）"
                );
                return Delivery::Helm;
            }
            Some(status) => {
                // 不在这里就地下结论：下面按对象痕迹判，但把理由说清楚，免得
                // 读日志的人以为 helm 被漏看了。
                warn!(
                    "投递探测: helm release cogneva 最新一版是 {status}（不是 deployed），不作为换轨依据"
                );
            }
            None => {}
        }
    }
    if let Some(found) = existing_cogneva_objects(namespace).await {
        info!(
            "投递探测: 已存在 cogneva 对象（{found}），没有走通的 helm release → 保持 apply（避免资源归属冲突与 tag 翻转）"
        );
        return Delivery::Apply;
    }
    if cluster_existed {
        if helm || ensure_helm().await {
            info!("投递探测: 复用既有集群 → helm install（release 可被 GitOps 接管）");
            return Delivery::Helm;
        }
        info!("投递探测: 复用既有集群但 helm 不可用 → 预渲染清单 apply（引导链零 helm 依赖）");
        return Delivery::Apply;
    }
    info!("投递探测: 元启动自建集群 → 预渲染清单 apply（命门链路零额外依赖）");
    Delivery::Apply
}

/// 命名空间里 Kubernetes 自己就会建、因此**不算** cogneva 痕迹的对象：任何命名空间
/// 都有这两样（k8s 1.20 起每个命名空间都带 root CA ConfigMap，default
/// ServiceAccount 更是从有命名空间起就有），探测读数要把它们剔掉。
const KUBERNETES_OWN_OBJECTS: [&str; 2] = ["serviceaccount/default", "configmap/kube-root-ca.crt"];

/// 痕迹探测面：命名空间里 cogneva 可能留下的对象种类。
///
/// 这份清单是**读**发布树读出来的，不是想出来的——早先的手写名单里
/// `statefulset/cogneva-postgres` 在集群与仓库里都不存在（真名是 `postgres`），而
/// 真在发布的 `daemonset/cogneva-buildah` 没人探：手写的名字错了不会报错，只会变成
/// 一次永远命不中的 kubectl，所以改成按种类整片读（见 `existing_cogneva_objects`），
/// 与发布树的对齐由 `install_trace_tests` 钉住。`secret` 不在发布树里（内部密钥由
/// init-secrets.sh 安装时生成），但它恰恰是"装到一半"最常见的痕迹，必须在。
const TRACE_KINDS: [&str; 17] = [
    "deployment",
    "daemonset",
    "statefulset",
    "cronjob",
    "job",
    "configmap",
    "secret",
    "serviceaccount",
    "persistentvolumeclaim",
    "service",
    "ingress",
    "role",
    "rolebinding",
    "networkpolicy",
    "resourcequota",
    "limitrange",
    "horizontalpodautoscaler",
];

/// 从 `kubectl get -o name` 的读数里取第一件**不是** Kubernetes 自建的对象。
///
/// 单独成函数是为了让判据能脱离 kubectl 被读：读数里只有 `default`
/// ServiceAccount 与 `kube-root-ca.crt` 时必须报"没有痕迹"（否则绿地安装会永远
/// 停在 apply 投递上）。
fn first_cogneva_trace(listing: &str) -> Option<&str> {
    listing
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !KUBERNETES_OWN_OBJECTS.contains(line))
}

/// 命名空间里是否已有 cogneva 管理的对象，返回第一个命中的名字（没有则 None）。
///
/// 判据刻意**不**只查 `deployment/cogneva`：真正要防的是"把别人管理的资源拿 helm
/// 再管一遍"。上一轮安装可能只走到一半（namespace 建了、Secret 建了、Deployment
/// 还没建），这时只查 Deployment 会得出"绿地"的结论，于是切到 helm install ——
/// helm 撞上已存在的 Namespace/Secret 直接失败，或者更糟：把 npm 的对象接管成
/// 自己的。所以对象面要从"工作负载"放宽到"这个命名空间里有没有 cogneva 的痕迹"。
/// 放宽的方式是把 `TRACE_KINDS` 整片一次读回来，而不是手写一串名字：名字错了没人
/// 报错，种类的键错了 kubectl 会拒（且测试会红）。
async fn existing_cogneva_objects(namespace: &str) -> Option<String> {
    let kinds = TRACE_KINDS.join(",");
    let out = Command::new("kubectl")
        .args(["-n", namespace, "get", &kinds, "-o", "name"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            first_cogneva_trace(&stdout).map(str::to_string)
        }
        // 命名空间不存在（绿地安装）时 kubectl 非零退出，这正是"没有痕迹"。
        _ => None,
    }
}

/// helm 归属三件套的键。helm 只接管**带自己标记**的对象：切投递方式时，命名空间
/// 里已有的对象缺这三样，helm install 会直接拒绝渲染结果（报"已存在且无法并入
/// 当前 release"的归属校验错误，提示里的 `--force` 是陷阱——它会重建资源）。
const HELM_MANAGED_BY_KEY: &str = cog_core::topology::MANAGED_BY_LABEL;
const HELM_MANAGED_BY_VALUE: &str = "Helm";
const HELM_RELEASE_NAME_KEY: &str = "meta.helm.sh/release-name";
const HELM_RELEASE_NS_KEY: &str = "meta.helm.sh/release-namespace";
const HELM_RELEASE_NAME: &str = "cogneva";

/// 归属补标的 merge patch 体。构造与断言都用这几个常量，避免手写 JSON 与常量
/// 各自漂移（打错了键名 helm 照样拒，而报错只会说"归属校验失败"）。
fn helm_ownership_patch(namespace: &str) -> String {
    format!(
        "{{\"metadata\":{{\"labels\":{{\"{HELM_MANAGED_BY_KEY}\":\"{HELM_MANAGED_BY_VALUE}\"}},\
         \"annotations\":{{\"{HELM_RELEASE_NAME_KEY}\":\"{HELM_RELEASE_NAME}\",\
         \"{HELM_RELEASE_NS_KEY}\":\"{namespace}\"}}}}}}"
    )
}

/// 从 apply 投递切到 helm 之前，给已存在的 cogneva 对象补归属标记。
///
/// 补标的面有**两个**，不是一个：
///
/// - **命名空间本身**：chart 自己渲染 Namespace，复用一个上一次 apply 建的、或使用者
///   手建的命名空间时 helm 会因它"存在但无归属标记"而拒绝。命名空间不在
///   `existing_cogneva_objects` 的读数里（它不是命名空间内的对象），所以这一件必须
///   单独补。
/// - **渲染清单里的每个对象**：库里的对象也会缺标记，条件是 **release 先存在、对象
///   后到**——演化部署器的 `kubectl apply`、上一轮的预渲染 apply、或手敲，都在 release
///   之外建对象。此时 `detect_delivery` 先看 release、照旧选 helm（release 生命周期
///   不能被 apply 接管；判据是它**最新一版 deployed**，failed 的 release 不算），
///   而 helm 4 拒绝接管任何"存在但没带三件套"的对象，升级当场
///   被拒、一个对象都没动。2026-10-11 实测就是这么卡住的：6 个对象（两个
///   NetworkPolicy、两个 host-ledger、一个 audit Service、一个 git-mirror PVC）由部署面
///   建出来、不带 release 标记，`helm upgrade` 直接失败。
///
/// 早先只补命名空间，依据的是一条**顺序假设**——"命名空间里有对象就说明还没建 release，
/// 探测会停在 apply"。它只在对象全部先于 release 出现时成立；release 先建、对象后到就
/// 破了，而那恰恰是"装完之后再演化"的常态，Cogneva 自己的部署器正是"后到"的那一类。
///
/// 补标的范围取**渲染清单里的对象**而不是命名空间里的全部对象：helm 只校验新清单里
/// 已有的对象，清单外的对象本就不该被这个 release 接管（例如 init-secrets.sh 建的
/// Secret 在 `secrets.create=false` 时并不随 chart 走）。渲染拿不到（`None`）时只补
/// 命名空间——绿地路径本来就一个对象都不存在，其余情况交付自己的报错更准确。
/// 补标用 merge patch，对象不存在时 kubectl 报 NotFound，按正常路径跳过。
async fn ensure_helm_ownership(rendered: Option<&str>, namespace: &str) -> Result<()> {
    let patch = helm_ownership_patch(namespace);
    let mut targets: Vec<String> = vec![format!("namespace/{namespace}")];
    if let Some(text) = rendered {
        for id in rendered_object_ids(text)? {
            if !targets.contains(&id) {
                targets.push(id);
            }
        }
    }
    let mut targeted = 0;
    for kind in &targets {
        let out = Command::new("kubectl")
            .args(["patch", kind, "-n", namespace, "--type=merge", "-p", &patch])
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await;
        match out {
            Ok(o) if o.status.success() => targeted += 1,
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                if !err.contains("NotFound") && !err.contains("not found") {
                    warn!("补 helm 归属标记失败 {kind}: {}", err.trim());
                }
            }
            Err(e) => warn!("补 helm 归属标记无法执行 {kind}: {e}"),
        }
    }
    if targeted > 0 {
        info!("已为 {targeted} 个既有对象补 helm 归属标记（managed-by=Helm / release=cogneva）");
    }
    Ok(())
}

/// 渲染文本里每个文档的 `kind/name`（kind 一律小写，kubectl 认），用于补归属标记。
///
/// 读不出来的文档不跳过而是整体失败，与 `clear_superseded_env_values` 同一个理由：
/// `serde_yaml` 出错时交回的迭代项不推进游标，一次 `continue` 就是永不返回的循环。
/// 这份文本是 helm 刚渲染成功交给我们的，读不出来是我们自己的问题，不该静默少补几个
/// 对象——少补的后果是 helm 升级在一个没说出口的对象上被拒。
fn rendered_object_ids(text: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(text) {
        let doc =
            serde_yaml::Value::deserialize(doc).with_context(|| "清单里有读不出来的 YAML 文档")?;
        let desired = serde_json::to_value(&doc)
            .with_context(|| "清单文档无法表达成 JSON（如非字符串键）")?;
        let (Some(kind), Some(name)) = (
            desired.get("kind").and_then(|v| v.as_str()),
            desired
                .get("metadata")
                .and_then(|m| m.get("name"))
                .and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        out.push(format!("{}/{}", kind.to_lowercase(), name));
    }
    Ok(out)
}

/// helm 客户端版本的唯一权威源。安装期按它下载 helm，CI 的部署 parity 与渲染产物
/// 门禁也按它装同一个版本——它们从 chart 现场渲染再比对清单，而不同 helm 版本渲染
/// 块标量的尾随空白不同，放任 CI 自行取版本会让门禁在与代码无关的地方红。
const HELM_VERSION: &str = "v4.2.4";

/// 确保 helm 客户端可用。仅在"复用既有集群、绿地部署、需要 helm 投递"时调用——
/// 元启动自建集群的命门链路永远走预渲染 apply，不下载 helm。
/// 下载候选：CN 首选华为云 helm 镜像（get.helm.sh 背后是 GitHub releases，
/// CN 直连不稳），海外首选 get.helm.sh；逐候选尝试，全失败返回 false 由调用方回落。
async fn ensure_helm() -> bool {
    if command_exists("helm").await {
        return true;
    }
    // helm 3/4 包内布局相同（linux-<arch>/helm）。
    let version = HELM_VERSION;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => {
            warn!("helm 自动安装不支持架构 {other}，回落 apply");
            return false;
        }
    };
    let huawei = format!(
        "https://mirrors.huaweicloud.com/helm/{version}/helm-{version}-linux-{arch}.tar.gz"
    );
    let official = format!("https://get.helm.sh/helm-{version}-linux-{arch}.tar.gz");
    let candidates = if cn_mirror() {
        [huawei, official]
    } else {
        [official, huawei]
    };
    info!("未检测到 helm，自动安装（多候选，失败自动换下一个）...");
    for url in candidates {
        let dir = match make_workdir("helm") {
            Ok(d) => d,
            Err(e) => {
                warn!("创建 helm 安装工作目录失败（{e:#}），回落 apply");
                return false;
            }
        };
        let tgz = dir.join("helm.tgz");
        // 过去这里只有 --connect-timeout：连接建得起来但被限速到 KB/s 时永远不返回。
        let ok = match curl_to_file(&url, &tgz, MANDATORY).await {
            Ok(()) => run(
                "sh",
                &[
                    "-c",
                    &format!(
                        "tar -xzf '{tgz}' -C '{dir}' && install -m 0755 '{dir}/linux-{arch}/helm' /usr/local/bin/helm",
                        tgz = tgz.display(),
                        dir = dir.display(),
                    ),
                ],
            )
            .await
            .is_ok(),
            Err(_) => false,
        };
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        if ok {
            info!("helm 安装完成（来源 {url}）");
            return true;
        }
        warn!("helm 下载/安装失败，换下一个候选: {url}");
    }
    warn!("helm 自动安装失败（所有候选不可达），回落预渲染清单 apply");
    false
}

/// 集群里是否已有同名 helm release（helm 3，release 存为集群内 Secret）。
/// release 最新一版的 status（`deployed` / `failed` / `pending-*` / …），没有同名
/// release 或读不出来时返回 `None`。
///
/// 用 `-o json` 而不是默认表格：`STATUS` 在表格里按空白列切，而 `UPDATED` 自带空格，
/// 列位一旦错开就会把一列时间读成状态——判据读错列比读不到更坏，因为它照样给出
/// 一个像样的字符串。
async fn helm_release_status(namespace: &str) -> Option<String> {
    let out = Command::new("helm")
        .args(["list", "-n", namespace, "-o", "json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    release_status_from_list_json(&out.stdout)
}

/// 从 `helm list -o json` 的输出里取同名 release 的 status。拆出来是为了让夹具能拿
/// 真实输出（2026-10-19 那次失败留下的 `"status":"failed"`）当样本，而不是自己拼一个
/// 形状——自己写的标本只证明解析器认得自己写的那份。
fn release_status_from_list_json(stdout: &[u8]) -> Option<String> {
    let releases: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    releases
        .as_array()?
        .iter()
        .find(|r| r.get("name").and_then(|v| v.as_str()) == Some(HELM_RELEASE_NAME))
        .and_then(|r| r.get("status"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
}

/// 一条 release 能不能独自决定投递方式：只有**最新一版 deployed** 才算这台集群
/// 归 helm 管。`failed` 说明上一次 helm 交付没走完，`pending-*` 说明它还没走完——
/// 两种都不是"helm 管着这台"的证据，用它们换轨等于让一次失败替一台健康的集群选路。
fn release_authorizes_helm(status: Option<&str>) -> bool {
    status == Some("deployed")
}

/// The observability stack is not part of the application chart: its endpoints
/// are consumed through `cogneva-json`, and the chart documents them as an
/// operator-provided service. The manifests live in the repository so the same
/// install applies them, and re-applying is idempotent.
async fn deploy_monitoring() -> Result<()> {
    for (label, relative) in [
        (
            "观测栈（Loki / Prometheus，命名空间 monitoring）",
            "deploy/monitoring",
        ),
        ("Redis 主从与 3 哨兵，命名空间 cogneva", "deploy/redis-ha"),
    ] {
        let dir = repo_root().join(relative);
        if !dir.is_dir() {
            bail!("清单目录不存在: {}", dir.display());
        }
        info!("应用{label}");
        run("kubectl", &["apply", "-f", &dir.to_string_lossy()]).await?;
    }
    Ok(())
}

async fn deploy_manifests(cluster_existed: bool, namespace: &str) -> Result<()> {
    let profile = detect_profile().await?;
    ensure_profile_fits_nodes(profile).await?;
    ensure_ingress_class_serves(profile).await?;
    // 实测更快的那家远端只用于排 seed 镜像列表与 landing 的克隆顺序：每个进程自己
    // 测（同一条测量腿），不再经 ConfigMap 传——那份对象没人写进交付清单，读它的
    // env 是一处交付树里不存在的引用。
    info!(remote = %git_mirror_word(preferred_git_mirror().await), "measured clone source");
    match detect_delivery(cluster_existed, namespace).await {
        Delivery::Apply => deploy_via_apply(profile, namespace).await,
        Delivery::Helm => match deploy_via_helm(profile, namespace).await {
            Ok(()) => Ok(()),
            Err(e) if helm_release_exceeds_object_limit(&format!("{e:#}")) => {
                // 这不是这台机器上的一次偶发失败：helm 把整份渲染集写进一个
                // release Secret，而 API 对单个对象的上限默认是 1MiB。同一份渲染集
                // 用 apply 交付时每个对象都各自装得下，所以换轨是**结构性**的，
                // 重试或调大任何数都不会变。代价说清楚：这条集群上没有 release
                // 记录，GitOps 工具接不了手。
                warn!(
                    "helm 装不下这次渲染集（release Secret 超过 API 单对象上限），\
                     改由预渲染清单 apply 交付；代价是这台集群没有 helm release 记录，\
                     GitOps 工具不能接管。原因：{e:#}"
                );
                deploy_via_apply(profile, namespace).await
            }
            Err(e) => Err(e),
        },
    }
}

/// helm 失败里唯一一种该换投递方式的：它要写的那个对象超过 API 的单对象上限。
///
/// 判据盯的是 release Secret 自己的名字（`sh.helm.release.v1.*`），不是"Too long"
/// 一句话：渲染产物的某个对象自己超限时，apply 也会以同样的原因失败，换轨只会把
/// 一条真错变成两次；而 release Secret 超限时，对象本身一个都没超。
fn helm_release_exceeds_object_limit(message: &str) -> bool {
    message.contains(".helm.release.") && message.contains("Too long")
}

async fn deploy_via_apply(profile: Profile, namespace: &str) -> Result<()> {
    let image = std::env::var("COGNEVA_IMAGE")
        .unwrap_or_else(|_| format!("localhost:30500/cogneva:{}", env!("CARGO_PKG_VERSION")));
    render_delivery::prepare_profile_dir(profile, namespace, &image).await?;
    let dir = rendered_manifest_dir(profile);
    if !dir.is_dir() {
        bail!(
            "渲染产物目录不存在: {}（源码不完整？请重新获取仓库）",
            dir.display()
        );
    }
    ensure_internal_secrets(namespace).await?;
    let rendered = render_manifests_for_cluster(&dir).await?;
    info!(
        "apply {} profile 清单（已按网络环境适配）",
        profile.dir_name()
    );
    // kubectl apply -f <dir> 按文件名字典序逐个处理，namespace.yaml 排在
    // configmap/deployment 等之后，空白集群首轮会整批 namespace not found；
    // 先幂等建命名空间再整目录 apply（K3s 多节点分支的镜像分发器也做过，幂等无害）
    run(
        "sh",
        &[
            "-c",
            &format!(
                "kubectl create namespace {namespace} --dry-run=client -o yaml | kubectl apply -f -"
            ),
        ],
    )
    .await?;
    // 卷声明在绑定后不可变（理由见 retain_existing_claims）：已存在的先摘出本次
    // apply 的输入集合、保留既有绑定并报出差异，否则一份改过的声明会被准入拒绝，
    // 而 `kubectl apply -f <目录>` 一处失败即中止整批——改过声明量的那几份卷就能
    // 把整套清单的安装一起打停。其余资源不受影响，仍整目录 apply。
    let kept = retain_existing_claims(&rendered, namespace).await?;
    // 同类问题、另一条判据：pod 模板的 env 在 apply 时按名字合并，清单改过的两种
    // 形状都留不下痕迹——从字面量改成 valueFrom 的那份残留 value 会让整批 apply
    // 在这一处中止，而清单不再声明的 Secret env 会原样留在对象上、没有任何路径去删
    // （理由见函数注释）。它和卷声明一样，必须在交付前处理，改清单本身解决不了。
    let cleared = clear_superseded_env_values_in_dir(&rendered, namespace).await?;
    if cleared > 0 {
        info!(
            count = cleared,
            "cleared env the manifests no longer declare, and env values they now inject from a source"
        );
    }
    if kept > 0 {
        info!(
            count = kept,
            "existing volume claims kept as bound (their spec is immutable, so they are not re-applied)"
        );
    }
    // 服务端 apply，不是客户端 apply。客户端 apply 会先把整份对象塞进
    // `kubectl.kubernetes.io/last-applied-configuration` 注解再写回集群，而注解
    // 的上限默认是 256KiB；投影出来的 cogneva-json 实测 709KB，客户端 apply 对它**永远**
    // 失败（2026-11-19 真机：`ConfigMap "cogneva-json" is invalid:
    // metadata.annotations: Too long`），而它前面的对象已经被写进去了——一次失败
    // 留下半套清单。服务端 apply 不写这条注解，对象体量只受 API 单对象上限约束；
    // helm 4 投递走的也是服务端 apply，两条路径因此落在同一种所有权模型上。
    //
    // `--force-conflicts`：换到服务端 apply 的第一轮，这些字段归旧写者所有
    // （客户端 apply 的 `kubectl-client-side-apply`、手工编辑、或上一次 helm），
    // 冲突会让整批中止。这份清单在 apply 投递的集群上是唯一写者，强制接管正是
    // 单写者边界的意思。
    run(
        "kubectl",
        &[
            "apply",
            "--server-side",
            "--force-conflicts",
            "-f",
            &rendered.to_string_lossy(),
        ],
    )
    .await
}

/// 卷声明是安装面对象，不是循环面对象：绑定后的 PVC spec 除 `resources.requests`
/// 外不可变（那个例外还要 StorageClass 支持扩容，local-path 不支持），
/// StorageClass 一旦绑定更是永远改不回来。对已存在的卷声明 apply 一份不同的声明
/// 必然被准入拒绝，而 `kubectl apply -f <目录>` 一处失败即中止整批。
///
/// 所以这里把已存在的卷声明从本次 apply 的输入里摘掉（临时产物目录是本进程独占
/// 的一次性拷贝，摘掉不动仓库里的清单），保留既有绑定，并把声明量与在用值的差异
/// 打出来。摘掉不等于"忽略"：声明够不够用由运行期持续的
/// `data_volume_over_declared_size` 规则对着在用 PVC 比对，比一次安装期的校核更
/// 贴近事实。
///
/// 返回摘掉（即已存在）的卷声明条数。
async fn retain_existing_claims(rendered: &Path, namespace: &str) -> Result<usize> {
    let mut kept = 0usize;
    for entry in std::fs::read_dir(rendered)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        let Some((name, declared)) = claim_declaration(&text) else {
            continue;
        };
        // 取不到在用值（不存在、查询失败、集群不可达）就当不存在，交给 apply 去
        // 创建：集群真的不可达时后续 apply 会报出真实错误，不在这里吞掉。
        let Some(live) = live_claim_storage(&name, namespace).await else {
            continue;
        };
        if declared.as_deref().and_then(quantity_bytes) != quantity_bytes(&live) {
            warn!(
                claim = %name,
                declared = declared.as_deref().unwrap_or("<none>"),
                live = %live,
                "existing volume claim keeps its bound declaration; the manifest declares a different size and cannot be applied (a bound claim's spec is immutable, and this storage class may not support expansion)"
            );
        }
        std::fs::remove_file(&path)
            .with_context(|| format!("移出已存在的卷声明失败：{}", path.display()))?;
        kept += 1;
    }
    Ok(kept)
}

/// 交付前清掉"清单已改用 `valueFrom`、对象上却还留着字面量 `value`"的残留 env。
///
/// 这类残留**改清单改不掉**：`kubectl apply` 的三方合并按 `name` 合并 env 条目，
/// 清单去掉的字段在没有 last-applied 注解的对象上会被当成"别人写的"原样保留，
/// 于是该条目同时带着 `value` 与 `valueFrom` 被准入拒绝——**这个对象从此永远
/// apply 不进去**，而报错指向清单（清单其实是对的）。实测形态：安全网关的
/// `COGNEVA_GITEE_OAUTH_CLIENT_SECRET` 从明文改成从 Secret 注入后，整批
/// `kubectl apply -f <目录>` 就在这一处中止，元启动停在这一步。
///
/// 判据在 `cog_core::contract::env_supersede`（纯函数、带测试）：只有"清单声明
/// 了 valueFrom、对象上同名条目还带 value"才动手，其余一律不碰。
async fn clear_superseded_env_values_in_dir(rendered: &Path, namespace: &str) -> Result<usize> {
    let mut cleared = 0usize;
    for entry in std::fs::read_dir(rendered)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let text = std::fs::read_to_string(&path)?;
        cleared += clear_superseded_env_values(&text, namespace).await?;
    }
    Ok(cleared)
}

/// 同上，输入是清单文本（helm template 的整份输出）。返回清掉的字段数。
async fn clear_superseded_env_values(text: &str, namespace: &str) -> Result<usize> {
    let mut cleared = 0usize;
    for doc in serde_yaml::Deserializer::from_str(text) {
        // 坏文档不许"跳过它继续下一条"：`serde_yaml` 解析出错时交回的迭代项**不推进
        // 游标**，同一条错误文档会被反复送回来 ⇒ 一次 `continue` 就是永不返回的循环
        // （烧满一核、零系统调用、零日志）。读不出来就整体失败：这份文本随后本来也要
        // 交给 apply，那里同样会拒，只是报得更晚、指向更远。
        let doc =
            serde_yaml::Value::deserialize(doc).with_context(|| "清单里有读不出来的 YAML 文档")?;
        let desired = serde_json::to_value(&doc)
            .with_context(|| "清单文档无法表达成 JSON（如非字符串键）")?;
        // `pod_workload` 而不是 `workload_identity`：备份 CronJob 的 pod 模板在
        // `jobTemplate` 下面，不认它，那个工作负载的凭证 env 就没人判。
        let Some((workload, _)) = cog_core::contract::env_supersede::pod_workload(&desired) else {
            continue;
        };
        let (kind, name) = (workload.kind.clone(), workload.name.clone());
        // 清单一般不写命名空间（由 apply 时的 -n 决定），此时用交付面这一个。
        let namespace = workload
            .namespace
            .clone()
            .unwrap_or_else(|| namespace.to_string());
        // 读不到现状（对象还不存在、查询失败）就什么都不做：首次安装本来就没有残留，
        // 集群不可达时后续交付会报出真实错误，不在这里吞掉。
        let Some(live) = live_object(&kind, &name, &namespace).await else {
            continue;
        };
        // 两类清理（清单改成 valueFrom 的残留 value、清单已不再声明的 Secret env）
        // 必须合进同一次 patch：下标都按同一份现状算，分开打得先重读一遍对象。
        let Some(plan) = cog_core::contract::env_supersede::env_cleanup_plan(&desired, &live)
        else {
            continue;
        };
        let names: Vec<&str> = plan.names.iter().map(String::as_str).collect();
        // 模板不可变的对象（`Job`）patch 不进去，见
        // `env_supersede::pod_template_is_mutable` 里记的那次现场。
        if !cog_core::contract::env_supersede::pod_template_is_mutable(&kind) {
            warn!(
                workload = %format!("{kind}/{name}"),
                envs = %names.join(", "),
                dropped = plan.dropped,
                "pod template is immutable on this kind; the env residue cannot be patched in place"
            );
            continue;
        }
        let out = Command::new("kubectl")
            .args([
                "-n",
                &namespace,
                "patch",
                &kind.to_lowercase(),
                &name,
                "--type=json",
                "-p",
                &serde_json::Value::Array(plan.ops).to_string(),
            ])
            .stdin(Stdio::null())
            .output()
            .await
            .with_context(|| format!("清理 {kind}/{name} 的残留 env 失败"))?;
        if !out.status.success() {
            bail!(
                "清理 {kind}/{name} 上被清单取代、或清单已不再声明的 env 失败（{}）：{}",
                names.join(", "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        info!(
            workload = %format!("{kind}/{name}"),
            envs = %names.join(", "),
            dropped = plan.dropped,
            "cleared env the manifest no longer declares, and env values it now injects from a source"
        );
        cleared += plan.names.len();
    }
    Ok(cleared)
}

/// 对象现状（`kubectl get -o json`）。不存在或查询失败返回 None。
async fn live_object(kind: &str, name: &str, namespace: &str) -> Option<serde_json::Value> {
    let out = Command::new("kubectl")
        .args([
            "-n",
            namespace,
            "get",
            &kind.to_lowercase(),
            name,
            "-o",
            "json",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// 从一份清单文本认出卷声明：返回（名字，声明的 requests.storage）。不是
/// PersistentVolumeClaim 的文档、以及解析不了的文本一律返回 None（后者留在
/// apply 输入集合里，让 kubectl 报出真实语法错误）。
fn claim_declaration(text: &str) -> Option<(String, Option<String>)> {
    let doc: serde_yaml::Value = serde_yaml::from_str(text).ok()?;
    if doc.get("kind")?.as_str()? != "PersistentVolumeClaim" {
        return None;
    }
    let name = doc.get("metadata")?.get("name")?.as_str()?.to_string();
    let declared = doc
        .get("spec")
        .and_then(|s| s.get("resources"))
        .and_then(|r| r.get("requests"))
        .and_then(|r| r.get("storage"))
        .and_then(|s| s.as_str())
        .map(str::to_string);
    Some((name, declared))
}

/// 集群里这条卷声明在用的 requests.storage。查不到（不存在、kubectl 失败、
/// 集群不可达）返回 None——调用方按"不存在"处理，由后续 apply 报出真实错误。
async fn live_claim_storage(name: &str, namespace: &str) -> Option<String> {
    let out = Command::new("kubectl")
        .args([
            "-n",
            namespace,
            "get",
            "pvc",
            name,
            "-o",
            "jsonpath={.spec.resources.requests.storage}",
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

/// helm 投递：chart + 同一套 profile values。profile 为渲染 apply 固化了
/// secrets.create=false，这里改回 true——helm install 时 lookup+randAlphaNum
/// 安装时生成密钥（升级复用既有 Secret，不轮换），无需 init-secrets.sh。
/// CN 网络用 --post-renderer 复用与 apply 路径同一张镜像/seed 替换表。
async fn deploy_via_helm(profile: Profile, namespace: &str) -> Result<()> {
    let chart = repo_root().join("deploy/helm/cogneva");
    let values = repo_root().join(format!(
        "deploy/helm/cogneva/profiles/{}.yaml",
        profile.dir_name()
    ));
    if !chart.is_dir() || !values.is_file() {
        bail!(
            "Helm chart 或 profile values 缺失（源码不完整？请重新获取仓库）: {} / {}",
            chart.display(),
            values.display()
        );
    }
    let mut overrides: Vec<(String, String)> = Vec::new();
    if cn_mirror() {
        // CN 适配走 values 覆盖（镜像站前缀），不依赖 helm
        // 版本相关的 post-renderer 机制，release 元数据完整保留。
        overrides = cn_helm_value_overrides(docker_mirror_host().await)?;
    }
    // seed 地址按实测顺序覆盖；非 CN 也走这里，两条投递路径才有同一份顺序。
    overrides.extend(seed_url_value_overrides(preferred_git_mirror().await));
    // 有状态副本数不是 values 里的一个数：chart 按这个实测输入算
    // `min(HA, readyServers)`，节点增减后下一次投递自然换值。零（读不到）交给
    // chart 的 floor 处理，这里不替它猜一个。
    overrides.push((
        "cluster.readyServers".to_string(),
        probe_ready_servers().await.to_string(),
    ));
    // 交付与预渲染必须拿到**逐字相同**的入参集合，否则清理所依据的清单不是交付的
    // 那一份（镜像站覆盖差异尤其隐蔽：渲染少一个 --set，对象与清单就对不上）。
    let common = helm_common_args(&chart, &values, &overrides, namespace);
    let args = helm_upgrade_args(&common);

    // 交付前先渲染一遍：既给残留 env 清理提供"将交付什么"的事实——最典型的是 env
    // 从字面量改成 valueFrom 后对象上残留的 value（详见 clear_superseded_env_values）
    // ——也给归属补标提供"这个 release 会接管哪些对象"。渲染失败不当门禁：交付自己的
    // 报错更准确，这里只少一次清理与一次补标。
    let rendered = helm_render(&common).await;
    if let Err(e) = &rendered {
        warn!("helm template 预渲染失败，跳过残留 env 清理: {e}");
    }
    // 补归属标记必须在交付**之前**：库里已有、却缺 release 三件套的对象会让 helm
    // 拒绝升级（详见 ensure_helm_ownership）。
    ensure_helm_ownership(rendered.as_deref().ok(), namespace).await?;
    if let Ok(text) = &rendered {
        let cleared = clear_superseded_env_values(text, namespace).await?;
        if cleared > 0 {
            info!(
                count = cleared,
                "cleared env the chart no longer declares, and env values it now injects from a source"
            );
        }
    }
    info!(
        "helm 投递 {} profile（upgrade --install，幂等）",
        profile.dir_name()
    );
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    // 收下 helm 自己的话：换投递方式的判据（release Secret 超过 API 单对象
    // 上限）只写在它的 stderr 里，`run` 的错误值里看不到。
    run_capturing_output("helm", &refs).await
}

/// `upgrade --install` 与 `template` 的公共入参（release 名、chart、命名空间、
/// values、镜像站覆盖）。两处共用一份，是为了让"清理依据的清单"与"交付的清单"
/// 不可能不同。
///
/// `mainlineDeployer.enabled=false` 不是默认值覆盖，而是**单写者边界**：helm 投递
/// 的集群里，chart 自带的部署器会用 `kubectl apply` 写同一批对象（Deployment 的
/// image、支撑 ConfigMap 等），而 helm 下一次升级走 server-side apply，会在这些
/// 字段上与 `kubectl-client-side-apply` 冲突——2026-10-19 实测，一次从未改过拓扑的
/// 升级失败在 20+ 个对象的所有权上。部署器那侧也不该反向拿起 helm：它的 Role
/// 刻意没有 Secret 与集群级写权限，而 helm 要写 release 状态 Secret。所以在
/// helm 投递的集群上关掉它，交付路径只剩 helm 一个写者；apply 投递的集群由
/// `deploy/k3s` 里的 `COGNEVA_MAINLINE_DEPLOYER_ENABLED=true` 打开，那条链上
/// 只有 kubectl apply 一个写者。
fn helm_common_args(
    chart: &Path,
    values: &Path,
    overrides: &[(String, String)],
    namespace: &str,
) -> Vec<String> {
    // 额度产物按 profile 各一份（同一份清单在不同拓扑下声明的卷不同，投影也就
    // 不是同一个数），文件名的主干与 profile values 相同。
    let governed_values = chart.join(format!(
        "values.resource-governance.{}.yaml",
        values
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let mut out: Vec<String> = vec![
        HELM_RELEASE_NAME.into(),
        chart.to_string_lossy().into_owned(),
        "-n".into(),
        namespace.into(),
        "-f".into(),
        values.to_string_lossy().into_owned(),
        // 额度不写在 values.yaml 里，它是渲染集的投影产物（见
        // deploy/scripts/project-resource-governance.py）。两条投递路径读同一个
        // 文件，否则 helm 装出来的命名空间没有额度，而 apply 装出来的有。
        "-f".into(),
        governed_values.to_string_lossy().into_owned(),
        "--set".into(),
        "secrets.create=true".into(),
        "--set".into(),
        "mainlineDeployer.enabled=false".into(),
    ];
    for (key, val) in overrides {
        out.push("--set".into());
        out.push(format!("{key}={val}"));
    }
    out
}

/// `upgrade --install` 在公共入参之外还要带的两项，单独成函数是为了让它们能被
/// 不带集群地断言。
///
/// `--force-conflicts` 不是保险位，是换轨那一刻的必需项：helm 4 用 server-side
/// apply 交付，而在被 apply 链写过的集群上，`kubectl` 之类的 field manager 已经
/// 持有 `spec.template.spec` 里的字段（最典型是容器 image）。SSA 遇到"同一字段
/// 另一个 manager 持有且值不同"就 409，整个升级失败，而**服务端 dry-run 照样
/// rc=0**——它不写字段、因而不触发冲突，所以 dry-run 在这一类失败上没有信息量
/// （2026-10-20 实测：同一组入参 dry-run 绿、真跑 20+ 对象冲突）。
///
/// 2026-10-20 在隔离命名空间里把这条链完整跑过一遍：先用 `kubectl set image`
/// 让 `kubectl-set` 持有容器 image，再跑同一条 upgrade，复现出与现网逐字相同的
/// `Apply failed with 1 conflict: conflict with "kubectl-set" … [name="cogneva"].image`；
/// 加上 `--force-conflicts` 重跑，rc=0、release deployed，事后 managedFields 里
/// 只剩 helm 一个写者。
///
/// 夺字段所有权与"关掉 apply 部署器"是同一个决定的另一半：单写者边界已经声明
/// 交付路径只剩 helm（见公共入参里的 `mainlineDeployer.enabled=false`），那么
/// 升级就该把已经存在的第二写者留下的字段收回来；不收回，第一次升级永远过不去，
/// release 就永远停在 failed。
fn helm_upgrade_args(common: &[String]) -> Vec<String> {
    let mut args: Vec<String> = vec!["upgrade".into(), "--install".into()];
    args.extend(common.iter().cloned());
    args.push("--create-namespace".into());
    args.push("--force-conflicts".into());
    args
}

/// 渲染 chart（不落地）：给交付前的一致性清理提供"将交付什么"的事实。
async fn helm_render(common: &[String]) -> Result<String> {
    let mut args: Vec<String> = vec!["template".into()];
    args.extend(common.iter().cloned());
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = Command::new("helm")
        .args(&refs)
        .stdin(Stdio::null())
        .output()
        .await
        .context("执行 helm template 失败")?;
    if !out.status.success() {
        bail!(
            "helm template 退出码非零: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// 公开镜像引用加国内镜像站前缀，规则与 K3s containerd registries / apply 路径
/// 的镜像站前缀同源：docker hub 官方镜像（无 `/`）补 `library/`，docker hub
/// 用户镜像（首段无 `.`）直接加前缀，quay.io 走南大 quay 站（daocloud 系未收录）。
fn cn_mirror_image(image: &str, mirror: &str) -> String {
    if let Some(rest) = image.strip_prefix("quay.io/") {
        return format!("quay.nju.edu.cn/{rest}");
    }
    // 写出来的 `docker.io/` 与不写是同一个仓库。带着它加前缀会变成
    // `<镜像站>/docker.io/<repo>`——镜像站上并不存在这个路径，实测 daocloud 直接回
    // `denied: invalid repository: "docker.io/unclecode/crawl4ai"`，而 kubelet 只会
    // 一直报 ImagePullBackOff，看不出是清单里的前缀写错了。
    let hub = image
        .strip_prefix("docker.io/")
        .or_else(|| image.strip_prefix("index.docker.io/"))
        .unwrap_or(image);
    if hub.contains('/') {
        format!("{mirror}/{hub}")
    } else {
        format!("{mirror}/library/{hub}")
    }
}

/// CN 网络下的 helm values 覆盖：镜像 tag 直接从 chart values.yaml 读取再改
/// 前缀（不硬编码 tag，chart 升版不漂移），seed 镜像列表整体倒序成 Gitee 优先
/// ——与 render_manifests_for_cluster 的整表旋转同义，两条投递路径网络适配一致。
/// 只置首位会把另一个镜像挤掉，CN 下 Gitee 不可达时就没有回退项了。
fn cn_helm_value_overrides(mirror: &str) -> Result<Vec<(String, String)>> {
    let parsed = chart_values()?;
    let mut out = cn_helm_image_overrides(&parsed, mirror);
    // seed 地址由 deploy_via_helm 按实测顺序单独追加，这里只管镜像前缀。
    let _ = &mut out;
    Ok(out)
}

/// seed 镜像列表的实测顺序：首选上游在前，另一个做回退。两条投递路径
/// （helm --set 与预渲染清单旋转）都从同一份实测结果取地址，不各写一份。
fn seed_url_value_overrides(preferred: &str) -> Vec<(String, String)> {
    let (first, second) = if preferred == GIT_MIRROR_GITEE {
        (GIT_MIRROR_GITEE, GIT_MIRROR_GITHUB)
    } else {
        (GIT_MIRROR_GITHUB, GIT_MIRROR_GITEE)
    };
    [
        ("evolution.gitRemote.seedUrls[0]", first),
        ("evolution.gitRemote.seedUrls[1]", second),
        ("sandboxExecutor.gitSeedUrls[0]", first),
        ("sandboxExecutor.gitSeedUrls[1]", second),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// 镜像部分的覆盖表（seed 地址另算），由 values.yaml **遍历生成**。
///
/// 这里从前是手写清单：六条镜像逐条列出，漏了 `backends.meilisearch` 与
/// `backends.seaweedfs`（两个都会走 docker.io 直连），而手写清单与 values.yaml
/// 是两份事实，chart 里每加一个后端就漂一次。改成遍历后，"values.yaml 里有什么
/// 镜像"就是唯一事实源。
///
/// 跳过集群内 registry 引用：那些镜像由 bootstrap 自己导入节点，加公网前缀反而
/// 会让 kubelet 去公网找一个不存在的仓库。
fn cn_helm_image_overrides(values: &serde_yaml::Value, mirror: &str) -> Vec<(String, String)> {
    public_image_refs(values)
        .into_iter()
        .map(|(key, reference)| (key, cn_mirror_image(&reference, mirror)))
        .collect()
}

/// values.yaml 里的全部**公开**镜像引用（遍历收集 + 去掉集群内 registry）。
/// 两条网络适配路径（helm `--set` 与清单文本替换）都从这一个函数取数，避免各自
/// 走一遍遍历、各自漏各自的。
fn public_image_refs(values: &serde_yaml::Value) -> Vec<(String, String)> {
    let mut refs = Vec::new();
    collect_image_refs(values, "", &mut refs);
    refs.retain(|(_, reference)| !is_in_cluster_image(reference));
    refs
}

/// 递归收集 YAML 里所有镜像引用，返回 (dotted 路径, 引用)。
///
/// 两种形态都收：`image: postgres:16-alpine`（字符串）与
/// `image: {repository: …, tag: …}`（映射，取 repository）。只认字符串形态会
/// 静默漏掉映射形态，而漏掉的后果是那个镜像在 CN 下走直连。
fn collect_image_refs(value: &serde_yaml::Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                let Some(key) = k.as_str() else { continue };
                let child = if path.is_empty() {
                    key.to_string()
                } else {
                    format!("{path}.{key}")
                };
                match key {
                    "image" => match v {
                        serde_yaml::Value::String(s) => out.push((child, s.clone())),
                        serde_yaml::Value::Mapping(_) => {
                            if let Some(serde_yaml::Value::String(repo)) = v.get("repository") {
                                out.push((format!("{child}.repository"), repo.clone()));
                            }
                        }
                        _ => {}
                    },
                    // `<某某>Image` 是本 chart 给「不是工作负载自己的那个镜像」起的
                    // 名字（容器边车、导出器）。同一个收集器要认它们：漏一个的后果不
                    // 是少一行日志，而是这个 Pod 在 CN 安装里直连 docker.io 拉到超时。
                    k if k.ends_with("Image") => {
                        if let serde_yaml::Value::String(s) = v {
                            out.push((child, s.clone()));
                        }
                    }
                    _ => collect_image_refs(v, &child, out),
                }
            }
        }
        serde_yaml::Value::Sequence(seq) => {
            for (i, item) in seq.iter().enumerate() {
                collect_image_refs(item, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// 镜像引用是否指向集群内 registry：host 段是 localhost，或带显式端口——集群内
/// registry 以 NodePort 暴露，引用里必然带端口，而公网仓库不带。这类引用的权威在
/// 集群内（镜像由 bootstrap 自己导入节点），加公网前缀会让 kubelet 去公网找一个
/// 不存在的仓库。
///
/// 没有 `/` 的引用（`postgres:16-alpine`、`registry:2`）是"name[:tag]"形态，没有
/// host 段，一律算公开镜像——把它们的 `:16-alpine` 读成端口就会把整个后端的镜像
/// 判成集群内，于是该加的镜像站前缀一条都不加。
fn is_in_cluster_image(reference: &str) -> bool {
    match reference.split_once('/') {
        None => false,
        Some((host, _)) => host == "localhost" || host.contains(':'),
    }
}

/// CN 网络下把 seed 镜像列表整体倒序（Gitee 置首）而不只留一个地址。清单里两个
/// 镜像都列着，只做「交换」才能保住回退项：逐个字符串替换会把两个都改成 Gitee。
/// 哨兵占位使交换对出现次数不敏感（两个 URL 出现几次就换几对）。
fn prefer_gitee_seed_mirrors(text: &str) -> String {
    const SENTINEL: &str = "__GIT_MIRROR_SWAP__";
    if !text.contains(GIT_MIRROR_GITHUB) {
        return text.to_string();
    }
    if !text.contains(GIT_MIRROR_GITEE) {
        // 只列了一个镜像（老清单/自定义 values）：直接换成 Gitee，与旧行为一致。
        return text.replace(GIT_MIRROR_GITHUB, GIT_MIRROR_GITEE);
    }
    text.replace(GIT_MIRROR_GITHUB, SENTINEL)
        .replace(GIT_MIRROR_GITEE, GIT_MIRROR_GITHUB)
        .replace(SENTINEL, GIT_MIRROR_GITEE)
}

/// 按运行网络环境处理预渲染 profile 产物副本。环境差异（containerd socket、
/// StorageClass、git-remote hostPath/PVC、ingress class）已在 CI 渲染时固化
/// 进各 profile，这里只做与网络可达性相关的替换：
/// - CN 模式 → 公开镜像加国内镜像站前缀（Docker Hub 被墙）；
/// - CN 模式 → seed 镜像列表倒序成 Gitee 优先（GitHub 拉取受限）。
///
/// 返回处理后的目录（kubectl apply 后即弃）。
async fn render_manifests_for_cluster(dir: &Path) -> Result<PathBuf> {
    let cn = cn_mirror();
    // 两家的响应各测一次，整批清单用同一个结果；不放进循环里逐文件重测。
    let gitee_preferred = preferred_git_mirror().await == GIT_MIRROR_GITEE;
    let out = make_workdir("manifests")?;
    // 替换表读不出来即失败：静默退回空表等于 CN 下公开镜像全走直连（必挂），
    // 而失败点会落在几十分钟后的镜像拉取超时上，看不见这里才是真因。
    let image_map = if cn {
        cn_image_map(&chart_values()?, docker_mirror_host().await)
    } else {
        Vec::new()
    };
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let mut text = std::fs::read_to_string(&path)?;
        for (from, to) in &image_map {
            text = text.replace(from.as_str(), to.as_str());
        }
        if gitee_preferred {
            text = prefer_gitee_seed_mirrors(&text);
        }
        std::fs::write(out.join(entry.file_name()), text)?;
    }
    Ok(out)
}

/// CN 模式公开镜像替换表：按探活选定的 docker 镜像站生成前缀，
/// 单站故障时下次安装自动换站（清单内嵌完整主机名，不走 containerd 回退）。
///
/// 替换项由 chart values.yaml 遍历生成，与 helm 投递的 --set 覆盖同源——两条投递
/// 路径过去各自手写一份清单，于是各自漏各自的（本路径漏 meilisearch / seaweedfs，
/// 还留着一个早已不在任何清单里的 mysql 条目）。清单文本层面替换，不解析重写
/// YAML：渲染产物里的注释与缩进保持原样。
fn cn_image_map(values: &serde_yaml::Value, mirror: &str) -> Vec<(String, String)> {
    public_image_refs(values)
        .into_iter()
        .map(|(_, reference)| {
            let mirrored = cn_mirror_image(&reference, mirror);
            (format!("image: {reference}"), format!("image: {mirrored}"))
        })
        .collect()
}

/// chart 基础 values.yaml 解析结果（两条网络适配路径共用一份读入与解析）。
fn chart_values() -> Result<serde_yaml::Value> {
    let path = repo_root().join(CHART_VALUES_FILE);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("读取 {} 失败", path.display()))?;
    Ok(serde_yaml::from_str(&text)?)
}

/// 等一个工作负载就绪时的轮询节拍。
// cap: fixed — 一拍的代价是一次 kubectl get；比它更密只是重复读同一份状态
// keep: 删掉后工作负载状态被无节拍地反复取，白烧 API；由「一拍一次 kubectl get」兜住
const WORKLOAD_POLL_SECS: u64 = 5;

/// 对象不在集群里时，判词里的那一句。按它把「该组件没部署」与「还没就绪」分开：
/// 两者在前台是同一条退出路径，处置完全不同（一个跳过、一个报失败）。
const WORKLOAD_NOT_FOUND_MARKER: &str = "does not exist in this cluster";

/// 镜像服务：申报的期望工期。空白机首拉 busybox（经镜像站）可能远超两分钟，而
/// 过了点只是说一句、继续等，所以它是申报而不是预算。
// cap: fixed — 申报的期望工期（过了点只说话）；空白机首拉镜像的时长由机器与镜像站决定
// keep: 删掉后镜像服务那一段的「比预期慢」没有读数，慢与坏分不开；由申报工期这条约定兜住
const IMAGE_SERVER_DECLARED: Duration = Duration::from_secs(600);

/// 镜像分发 DaemonSet：逐节点导入整包镜像，时长随节点数与盘速变。
// cap: fixed — 申报的期望工期（过了点只说话）；逐节点导入的时长由节点数与盘速决定
// keep: 删掉后逐节点导入那一段的「比预期慢」没有读数，慢与坏分不开；由申报工期这条约定兜住
const IMAGE_DISTRIBUTOR_DECLARED: Duration = Duration::from_secs(900);

/// 集群内 registry：播种基镜像前它自己要先起来，而它自己也可能在拉镜像。
// cap: fixed — 申报的期望工期（过了点只说话）；registry 自己的启动时长由镜像与盘速决定
// keep: 删掉后 registry 启动那一段的「比预期慢」没有读数，慢与坏分不开；由申报工期这条约定兜住
const REGISTRY_DECLARED: Duration = Duration::from_secs(900);

/// 装机完成前的就绪门禁：两个工作负载各自滚动完成。
// cap: fixed — 申报的期望工期（过了点只说话）；它只说「比预期慢」，不收尾
// keep: 删掉后就绪那一段的「比预期慢」没有读数，慢与坏分不开；由申报工期这条约定兜住
const READY_DECLARED: Duration = Duration::from_secs(180);

/// 等一个 Deployment / DaemonSet 就绪，收尾只认**平台自己写的证据**。
///
/// 每拍读两样：这一代模板被控制器处理到哪一步、副本数与就绪数；以及平台写在
/// `Progressing` 条件上的原因。收尾只有两种——对象自己说齐了；或者控制器在它自己的
/// `progressDeadlineSeconds` 内看不到任何推进，写下 `ProgressDeadlineExceeded`。
///
/// 没有任何一道钟在这里收尾。空白机上首拉镜像、把镜像页写回盘都可能比任何一道钟长，
/// 而那段时长与「这个组件坏了」是两件事：按钟收尾会把一次本来会自己好的装机判成失败，
/// 而引导器一旦把「部署完成」交出去，使用者看到的是一个打不开也不能自愈的系统。
/// 真正停住的东西不会漏掉：控制器的进度死线是它自己量的，推进一次就重新起算。
struct WorkloadSettle<'a> {
    namespace: &'a str,
    /// `deployment` 或 `daemonset`：词表只有这两条，读法按它选。
    kind: &'a str,
    name: &'a str,
}

/// 工作负载读数的前两格：模板代数、控制器已经处理到的代数。两种读法都从这两格开始。
const WORKLOAD_READOUT_HEAD: &str = "jsonpath={.metadata.generation}|{.status.observedGeneration}|";
/// 读数的最后一格：平台写在 `Progressing` 条件上的原因（`ProgressDeadlineExceeded`
/// 就是从这里读到的）。
const WORKLOAD_READOUT_TAIL: &str = "{.status.conditions[?(@.type==\"Progressing\")].reason}";

impl cog_core::declared_wall::SettleProbe for WorkloadSettle<'_> {
    type State = String;

    async fn step(&mut self) -> Result<cog_core::declared_wall::Step<String>, String> {
        use cog_core::declared_wall::Step;
        // 读法与 `cog-reflection` 那一侧同形：代数、观测到的代数、副本数、以及平台
        // 写的原因。竖线占位保证缺字段（omitempty 的 updatedReplicas 等）不顶掉后面
        // 字段的位置。
        // 两种工作负载共用的头与尾各写一次：头是「这一代被处理到哪一步」，尾是平台写在
        // `Progressing` 上的原因。抄第二遍的那一刻，改一处不会让另一处跟着改，而两处读
        // 的是同一个判据。
        let middle = if self.kind == "daemonset" {
            "{.status.desiredNumberScheduled}|{.status.numberReady}|\
             {.status.updatedNumberScheduled}|"
        } else {
            "{.spec.replicas}|{.status.updatedReplicas}|{.status.readyReplicas}|\
             {.status.unavailableReplicas}|"
        };
        let query = format!("{}{middle}{}", WORKLOAD_READOUT_HEAD, WORKLOAD_READOUT_TAIL);
        let out = Command::new("kubectl")
            .args([
                "-n",
                self.namespace,
                "get",
                self.kind,
                self.name,
                "-o",
                &query,
            ])
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("无法执行 kubectl get {} {}: {e}", self.kind, self.name))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            // 对象不在：外部自己给的答案（该组件未部署），不是「还没动」。
            if stderr.contains("NotFound") || stderr.contains("not found") {
                return Ok(Step::Failed(format!(
                    "{} {} {WORKLOAD_NOT_FOUND_MARKER}: {stderr}",
                    self.kind, self.name
                )));
            }
            // 连不上、没权限：这一眼看不清，等待继续，日志留一行。
            return Err(if stderr.is_empty() {
                format!(
                    "kubectl get {} {} returned no message",
                    self.kind, self.name
                )
            } else {
                stderr
            });
        }
        let readout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if workload_settled(self.kind, &readout) {
            return Ok(Step::Done(readout));
        }
        // 判词只属于**当前这一代**：`apply` 之后的第一眼往往早于控制器，那一段读数
        // 里可能还带着上一代的 `ProgressDeadlineExceeded`，认了它就会把刚下发的一代
        // 在第一次采样上判成坏的。代数追上了再说平台这一句话。
        let (generation, observed) = cog_core::declared_wall::readout_generation(&readout);
        if cog_core::declared_wall::platform_declares_stall(generation, observed, &readout) {
            return Ok(Step::Failed(format!(
                "{} {} was declared stalled by the platform ({}): its controller saw no progress \
                 for its own progress deadline (last: {readout})",
                self.kind,
                self.name,
                cog_core::declared_wall::PROGRESS_DEADLINE_EXCEEDED
            )));
        }
        Ok(Step::Moving(readout))
    }
}

/// 这一代模板被控制器处理过了没有：`observedGeneration` 追上 `metadata.generation`。
///
/// 没有这一条，`apply` 之后的第一眼读到的仍是上一代的账——那份账可能已经是齐的，
/// 也可能是判死的。
fn workload_generation_observed(readout: &str) -> bool {
    let (generation, observed) = cog_core::declared_wall::readout_generation(readout);
    cog_core::declared_wall::generation_reaches(generation, observed)
}

fn readout_number<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<i64> {
    parts.next()?.trim().parse().ok()
}

/// 状态里的一个副本数：字段缺席按 0 读。
///
/// Deployment 的 `status.updatedReplicas` / `readyReplicas` / `unavailableReplicas`
/// 都带 omitempty：值为 0 时 API 根本不写这一格。健康部署的现场读数因此是
/// `2|2|1|1|1||NewReplicaSetAvailable`——`unavailableReplicas` 那一格是空的。
/// 把「API 省掉一个 0」当成「没读到」会让一个已经 1/1 Running 的工作负载永远等不齐
/// （空白机引导实测：registry 就绪后等待仍每 5 秒重读一次，直到申报工期过了还在等）。
/// 读失败是另一条路：kubectl 非零退出，进不到这里。
fn readout_count<'a>(parts: &mut impl Iterator<Item = &'a str>) -> i64 {
    parts
        .next()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// 这份读数说这个工作负载齐了没有。
///
/// 期望值取自对象自己的读数，不在这里另抄一份——抄下来的数在 chart 改了之后会与
/// 清单分叉，而这正是「按对象说齐了没有」要免掉的那类副本。
///
/// 副本数这几格的缺席按 0 读（见 [`readout_count`]），但**期望**那一格缺席回答「没齐」：
/// spec 里那一格是平台缺省过的，读不到说明这份读数不是这个对象的。
/// 期望为 0 也不算齐：它说的是这个组件没在跑，不是「跑够了」。
fn workload_settled(kind: &str, readout: &str) -> bool {
    if !workload_generation_observed(readout) {
        return false;
    }
    let mut parts = readout.split('|').skip(2);
    if kind == "daemonset" {
        let (Some(desired), Some(ready), Some(updated)) = (
            readout_number(&mut parts),
            readout_number(&mut parts),
            readout_number(&mut parts),
        ) else {
            return false;
        };
        ready >= desired && updated >= desired
    } else {
        let Some(want) = readout_number(&mut parts) else {
            return false;
        };
        let updated = readout_count(&mut parts);
        let ready = readout_count(&mut parts);
        let unavailable = readout_count(&mut parts);
        want > 0 && ready >= want && updated >= want && unavailable == 0
    }
}

#[cfg(test)]
mod workload_settle_tests {
    use super::*;

    #[test]
    fn a_healthy_deployment_whose_unavailable_count_is_omitted_is_settled() {
        // 现场读数：registry 在 cogneva 命名空间里 1/1 Running 时看到的就是这一串。
        // `unavailableReplicas` 等于 0，API 不写这一格，读数里留一个空段。
        assert!(workload_settled(
            "deployment",
            "2|2|1|1|1||NewReplicaSetAvailable"
        ));
        assert!(!workload_settled(
            "deployment",
            "2|1|1|1|1||NewReplicaSetAvailable"
        ));
        // 仍在交替：新副本还没建齐，旧副本还占着，unavailable 出现在读数里。
        assert!(!workload_settled(
            "deployment",
            "2|2|1|1|1|1|ReplicaSetUpdated"
        ));
        // 缺 ready/updated 两格说的是 0，不是「读到了够多」。
        assert!(!workload_settled(
            "deployment",
            "2|2|1|||NewReplicaSetAvailable"
        ));
        // 期望副本为 0 的部署没有在跑，不能算齐。
        assert!(!workload_settled("deployment", "2|2|0||||"));
        // 期望那格读不到：不知道要几个，就不说齐了。
        assert!(!workload_settled("deployment", "2|2||1|1||"));
    }

    #[test]
    fn a_healthy_daemonset_still_needs_its_scheduled_and_updated_counts() {
        // DaemonSet 的 `desiredNumberScheduled` / `numberReady` 不带 omitempty，
        // 齐了的时候三格都在。
        assert!(workload_settled("daemonset", "2|2|1|1|1|"));
        assert!(!workload_settled("daemonset", "2|2|1|1||"));
    }
}

/// 等一个工作负载就绪，`declared` 只是申报的期望工期：过了点由控制律说一句、继续等。
async fn wait_workload_ready(
    namespace: &str,
    kind: &str,
    name: &str,
    declared: Duration,
    what: &str,
) -> Result<String> {
    cog_core::declared_wall::wait_for_settled_with(
        declared,
        what,
        &format!("bootstrap-{kind}-{name}"),
        Duration::from_secs(WORKLOAD_POLL_SECS),
        WorkloadSettle {
            namespace,
            kind,
            name,
        },
    )
    .await
    .map_err(anyhow::Error::msg)
}

/// 就绪门禁：两个 Deployment 都滚动完成才算装机完成。
///
/// 未就绪**不是**告警：调用方在这之后就会打印"部署完成"、建端口转发、打开浏览器
/// ——把一个没起来的系统当成功交出去，使用者看到的是一个打不开的页面，而唯一的
/// 线索被埋在告警里。所以未就绪即返回 Err（非零退出），并且把排查入口一并给出：
/// 只说"失败"等于把排查成本原样退回给使用者。
///
/// 对象不存在按"该组件未部署"处理：chart 支持 `securityGateway.enabled=false`，
/// 而这里拿不到对象时无法区分"被关掉"与"没建出来"。
async fn wait_ready(namespace: &str) -> Result<()> {
    let mut not_ready = Vec::new();
    for deploy in [
        cog_core::topology::MAIN_DEPLOYMENT,
        cog_core::topology::SECURITY_GATEWAY,
    ] {
        let what = format!("deployment/{deploy}");
        let detail =
            match wait_workload_ready(namespace, "deployment", deploy, READY_DECLARED, &what).await
            {
                Ok(_) => continue,
                Err(e) => e.to_string(),
            };
        if detail.contains(WORKLOAD_NOT_FOUND_MARKER) {
            warn!("deployment/{deploy} 不存在，视为该组件未部署（安全网关注销？）");
            continue;
        }
        warn!("deployment/{deploy} 未就绪: {detail}");
        not_ready.push(deploy);
    }
    if !not_ready.is_empty() {
        let hints: Vec<String> = not_ready
            .iter()
            .map(|d| format!("kubectl -n {namespace} logs deploy/{d} --tail=100"))
            .collect();
        bail!(
            "部署未就绪（{}），装机未完成：kubectl -n {namespace} get pods -o wide; {}",
            not_ready.join(", "),
            hints.join("; ")
        );
    }
    Ok(())
}

/// 三段语义化版本比较：a < b 返回 true；段数不齐补 0，非数字段按 0。
fn version_lt(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (va, vb) = (parse(a), parse(b));
    for i in 0..va.len().max(vb.len()) {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        if x != y {
            return x < y;
        }
    }
    false
}

/// 装机完成后最佳努力检测官方是否已发布更新版本。只提示、绝不自动升级；
/// 离线、超时、解析失败一律静默返回，不阻塞命门装机链路。
/// （标准 `curl .../main/bootstrap.sh` 用户装的就是 main 最新，通常不触发；
///  主要服务用了旧离线介质 / 旧脚本安装的场景。）
async fn maybe_warn_outdated() {
    let current = env!("CARGO_PKG_VERSION");
    let Ok(client) = reqwest::Client::builder()
        .timeout(OUTDATED_PROBE_TIMEOUT)
        .build()
    else {
        return;
    };
    // CN 首选 Gitee（国内可达），GitHub API 兜底；拿到任一有效响应即止。
    let endpoints = if cn_mirror() {
        [
            "https://gitee.com/api/v5/repos/hcipengm/cogneva/releases/latest",
            "https://api.github.com/repos/hcipengm/cogneva/releases/latest",
        ]
    } else {
        [
            "https://api.github.com/repos/hcipengm/cogneva/releases/latest",
            "https://gitee.com/api/v5/repos/hcipengm/cogneva/releases/latest",
        ]
    };
    for url in endpoints {
        let Ok(resp) = client.get(url).send().await else {
            continue;
        };
        let Ok(body) = resp.text().await else {
            continue;
        };
        let Some(tag) = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("tag_name")
                    .and_then(|t| t.as_str())
                    .map(str::to_string)
            })
        else {
            continue;
        };
        let latest = tag.trim_start_matches('v').trim();
        if version_lt(current, latest) {
            let page = if cn_mirror() {
                "https://gitee.com/hcipengm/cogneva/releases"
            } else {
                "https://github.com/hcipengm/cogneva/releases"
            };
            info!(
                "检测到新版本 v{latest}（当前安装 v{current}）。更新说明与镜像包见发布页：{page}"
            );
        }
        return;
    }
}

/// 尝试用系统默认浏览器打开 WebUI（2.5.6）；失败仅告警，不影响自毁退出。
async fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        Some("open")
    } else if cfg!(target_os = "windows") {
        Some("rundll32")
    } else {
        Some("xdg-open")
    };
    let Some(opener) = opener else { return };
    let args: Vec<&str> = if opener == "rundll32" {
        vec!["url.dll,FileProtocolHandler", url]
    } else {
        vec![url]
    };
    match Command::new(opener)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => info!("已在默认浏览器打开 {url}"),
        Err(e) => warn!("自动打开浏览器失败（{e}），请手动访问 {url}"),
    }
}

/// 幂等后台 port-forward。Lima/WSL2 场景靠它把 svc 暴露到 VM 网络
/// （--address 0.0.0.0），再经 Lima portForwards / WSL localhostForwarding
/// 到达宿主浏览器；裸 Linux 上则直接对外提供 WebUI 入口。
/// 端口已在监听则跳过；失败仅告警并打印手动命令，不影响自毁退出。
async fn ensure_port_forward(webui: &str, namespace: &str) {
    // 宿主这一侧监听哪个端口取自 WebUI 地址（操作者要看的那条 URL），Service 那一侧
    // 的端口取自 Service 自己：`8080` 曾经写死在这里，等于把 `gateway.httpPort` 抄了
    // 一份——values 挪了端口之后，port-forward 把浏览器转到 Service 上没有的端口，
    // 而这条命令自己报「已建立」。
    let service = cog_core::topology::MAIN_DEPLOYMENT;
    let target = match declared_service_port(namespace, service, "http", "port").await {
        Ok(port) => port,
        Err(e) => {
            warn!("读不到 svc/{service} 的 http 端口，这次不建 port-forward：{e:#}");
            return;
        }
    };
    let port = webui
        .rsplit(':')
        .next()
        .and_then(|s| s.trim_end_matches('/').parse::<u16>().ok())
        .unwrap_or(target);
    if tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
    {
        info!("端口 {port} 已在监听，跳过 port-forward");
        return;
    }
    let spec = format!("{port}:{target}");
    let service_ref = format!("svc/{service}");
    match Command::new("kubectl")
        .args([
            "-n",
            namespace,
            "port-forward",
            "--address",
            "0.0.0.0",
            &service_ref,
            &spec,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => {
            info!("已后台建立 port-forward: 0.0.0.0:{port} → {service_ref}:{target}")
        }
        Err(e) => warn!(
            "自动 port-forward 失败（{e}），请手动执行: \
             kubectl -n {namespace} port-forward --address 0.0.0.0 {service_ref} {spec}"
        ),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Arguments are settled first, before the tracing subscriber and before the
    // asset unpacking below — the latter writes a work directory, and a run
    // that only prints the usage must not leave one behind.
    let command = match cli::Command::parse(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(unknown) => {
            eprintln!("cogneva-bootstrap: 无法识别的参数: {unknown}");
            eprintln!("{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    match command {
        cli::Command::Help => {
            println!("{}", cli::USAGE);
            return Ok(());
        }
        cli::Command::Version => {
            println!("cogneva-bootstrap {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        cli::Command::Run
        | cli::Command::NodeIo
        | cli::Command::Governance
        | cli::Command::Join
        | cli::Command::JoinAgentInstall
        | cli::Command::Admitter
        | cli::Command::AdmitterInstall => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // 在一切读集群的步骤之前把 kubeconfig 的位置定下来：`run` 的「复用现有集群」
    // 探测、K3s 安装后的等待、`governance` 的 apply 都读同一个位置，晚一处就只
    // 有那一处失败，而报错会指到「集群没起来」上。
    adopt_k3s_kubeconfig();

    // `join` is the agent side of adding a node. It writes the agent config and
    // runs the installer, and stops here: before the asset unpacking below and
    // before anything that reads or provisions a cluster from this machine.
    if command == cli::Command::Join {
        return join_cluster().await;
    }

    // `admitter` is the cluster side of the same handshake: it answers LAN
    // discovery and hands a join token to a peer that is not a node yet.
    if command == cli::Command::Admitter {
        let config = admitter::Config::from_env()?;
        let (http, udp) = admitter::spawn(config).await?;
        info!("admitter 服务中：HTTP {http}，LAN 发现 {udp}");
        return std::future::pending::<Result<()>>().await;
    }

    // `admitter-install` writes and starts the same unit the install path
    // writes after a server is up, without touching the rest of the cluster.
    if command == cli::Command::AdmitterInstall {
        install_admitter_unit().await?;
        return Ok(());
    }

    // `join-agent-install` writes the node-side trigger. It must run before
    // asset unpacking: installing a unit is not a reason to leave a workdir on
    // the host, and the unit runs the same `join` path directly.
    if command == cli::Command::JoinAgentInstall {
        install_join_agent_unit().await?;
        return Ok(());
    }

    // `node-io` touches exactly one file and installs nothing, so it stops here:
    // before the asset unpacking below (which writes a work directory) and
    // before anything that reads the cluster.
    if command == cli::Command::NodeIo {
        return node_io_subcommand().await;
    }

    let noninteractive = std::env::var("COGNEVA_BOOTSTRAP_NONINTERACTIVE")
        .ok()
        .as_deref()
        == Some("1");

    info!("== Cogneva 元启动引导器 ==");

    // 预编译路径：引导器自带全部部署资产，解包后把 repo_root 指向解包目录。
    // 两种情况保持磁盘源码树优先：bootstrap.sh 源码构建会显式 export
    // COGNEVA_REPO_ROOT；开发者在仓库根直接运行时 cwd 下就是 deploy/。
    if std::env::var(REPO_ROOT_ENV).is_err()
        && !Path::new("deploy/helm/cogneva/Chart.yaml").is_file()
    {
        let assets = materialize_assets()?;
        std::env::set_var(REPO_ROOT_ENV, &assets);
        info!("部署资产已从二进制内嵌内容解包 → {}", assets.display());
    }

    // `governance` reads the rendered tree and talks to the cluster; it stops
    // here, before the install path's hardware probing, host directories and
    // root requirement. It sits after asset unpacking so a prebuilt binary has
    // a tree to read, and before anything that would provision one.
    if command == cli::Command::Governance {
        return governance_subcommand().await;
    }

    #[cfg(not(target_os = "linux"))]
    warn!(
        "引导器需在 Linux 运行层内执行，当前为 {}。\
         macOS 请改用 bootstrap.sh（自动经 Lima 虚拟机），Windows 请改用 bootstrap.ps1（自动经 WSL2）",
        std::env::consts::OS
    );

    info!("LLM 接入不在引导器做：部署完成后由 WebUI 强制向导完成（全自动零问答）");

    // 身份在这一步结算：下面每一步都在写系统目录（/etc/rancher、/var/lib/cogneva-data、
    // apt），非 root 跑下去只会在某个深处的写操作上 EACCES，而那个位置的报错通常
    // 指向不相干的一步。`--help` / `--version` 已在上面的参数结算里返回，不经过这里。
    privileges::require_root("元启动（安装集群并部署）")?;

    // 只有一条入口：本机还不是 server 时，先看能不能看见已有集群。看得见就以
    // agent 加入并结束；看不见才走安装。空白机因此不需要换一条命令。
    if command == cli::Command::Run && join_if_discovered().await? {
        return Ok(());
    }

    let hw = probe_hardware().await;
    info!(
        "硬件探测: {} 核 / {} MiB / {} / {} 节点",
        hw.cpu_cores, hw.mem_total_mb, hw.arch, hw.nodes
    );
    let decision = decide_provision(&hw).await;
    info!(
        "供给决策: distro={:?} 多节点={} 回落={:?}",
        decision.distro, decision.multi, decision.fallback_reason
    );

    let intent = IntentConfig {
        distro: decision.distro,
        multi: decision.multi,
        fallback_reason: decision.fallback_reason.clone(),
        hardware: hw.clone(),
    };
    let intent_path =
        std::env::var("COGNEVA_INTENT_CONFIG").unwrap_or_else(|_| "intent_config.yaml".into());
    std::fs::write(&intent_path, serde_yaml::to_string(&intent)?)?;
    info!("已生成 {intent_path}");

    // Settle the namespace here, before anything is written to the cluster: it is
    // a fact this chart declares, and every kubectl/helm call below reads this
    // copy instead of one of its own. Reading it needs no cluster, so the
    // management plan written just below can carry the same name.
    let namespace = declared_namespace()?;
    info!("部署命名空间 {namespace}（读自 chart 的 global.namespace）");

    // k8m 管理计划（审计 2.5.2/2.5.3）：统一声明式部署计划 + backend 自动选择。
    let plan = cogneva_bootstrap::ManagementPlan::for_environment(
        std::env::var(cog_core::env::RUN_ENV).unwrap_or_else(|_| "default".into()),
        &cogneva_bootstrap::HardwareProfile {
            memory_gb: (hw.mem_total_mb / 1024).max(1),
            cpu_cores: hw.cpu_cores as u32,
            nodes: hw.nodes as u32,
        },
        decision.distro,
        namespace.as_str(),
    );
    let plan_path =
        std::env::var("COGNEVA_MANAGEMENT_PLAN").unwrap_or_else(|_| "management_plan.yaml".into());
    std::fs::write(&plan_path, plan.to_yaml()?)?;
    info!("已生成 {plan_path}（backend 自动选择已内嵌）");

    // 投递方式探测需要知道集群是"本次安装"还是"复用既有"：安装前取样。
    let cluster_existed = cluster_ready().await;
    match decision.distro {
        // K3s：单节点本机装 server；多节点先起 server，其余节点自己加入。
        Distro::K3s if !decision.multi => {
            install_k3s(&hw).await?;
            annotate_this_node().await;
        }
        Distro::K3s => ensure_multi_node_cluster(&hw).await?,
        // kubespray：跑官方镜像新建标准 Kubernetes（本机为控制面）。
        Distro::Kubespray => kubespray::run_kubespray(&[]).await?,
    }
    if decision.distro == Distro::K3s {
        ensure_default_local_class_expands().await;
    }
    ensure_buildah().await?;
    ensure_buildah_mirror().await?;
    ensure_firecracker().await?;
    ensure_git().await?;
    if probe_nodes().await > 1 {
        // 多节点：git-remote 走集群卷（渲染时选 PVC 变体），宿主 bare 仓库不再使用
        info!("多节点集群：git-remote 走集群卷，跳过宿主 bare 仓库 seed");
    } else {
        ensure_git_remote().await?;
        // 单节点 profile 打开模型权重挂载（多节点 profile 关闭），hostPath 容量
        // 不存在时网关 Pod 会 FailedMount。目录在、权重不在是另一回事，见函数注释。
        ensure_model_weights_dir()?;
    }
    ensure_runtime_image(decision.distro, decision.multi, &namespace).await?;
    deploy_manifests(cluster_existed, &namespace).await?;
    deploy_monitoring().await?;
    // 清单 apply 后 registry 才存在；四部署 pin registry :local，播种是硬依赖。
    seed_cluster_registry(&namespace).await?;
    kick_image_pull_pending(&namespace).await?;
    wait_ready(&namespace).await?;
    // After wait_ready: every node is registered and Running, so a node whose
    // account cannot be read is a broken reading, not a node that has not
    // joined yet.
    warn_if_nodes_hold_back_nothing().await;

    // 零参数入群的集群侧：让本 server 回答发现广播并发放凭证。装不上不拦安装，
    // 但要把「新节点会退回带参数 join」说清楚。
    if let Err(e) = install_admitter_unit().await {
        warn!("admitter 常驻单元未装上（新节点将退回带参数 join）：{e}");
    }

    let webui =
        std::env::var("COGNEVA_WEBUI_URL").unwrap_or_else(|_| "http://localhost:8080".into());
    ensure_port_forward(&webui, &namespace).await;
    info!("部署完成，WebUI 地址: {webui}");
    maybe_warn_outdated().await;
    if !noninteractive {
        open_browser(&webui).await;
    }

    info!("引导器使命完成，退出");
    Ok(())
}

#[cfg(test)]
mod home_dir_tests {
    use super::*;

    /// 家目录跟着运行者走：`$HOME` 说了就听它的，没说就问这台机器「我是谁」，
    /// 而不是回落到某一种安装方式的家目录。
    #[test]
    fn the_home_directory_comes_from_who_is_running_it() {
        assert_eq!(
            home_dir(Some("/tmp/some-home")),
            Some(PathBuf::from("/tmp/some-home"))
        );
        // 空串与空白不算声明：一个空的 `$HOME` 里拼出来的 `.kube/config`
        // 会落在当前目录下，那既不是谁的家目录，也不是谁想要的。
        assert_eq!(home_dir(Some("   ")), std::env::home_dir());
        assert_eq!(home_dir(None), std::env::home_dir());
        assert!(
            std::env::home_dir().is_some(),
            "这条断言本身依赖的读法在这台机器上读不出家目录，判据也就无从谈起"
        );
    }
}

#[cfg(test)]
mod namespace_tests {
    use super::*;
    use crate::checkout::{rendered_root, repo_root};

    fn tree() -> std::path::PathBuf {
        repo_root()
    }

    /// 三条投递路径交付的是同一份声明：每套渲染清单里的 Namespace 对象必须就是
    /// `declared_namespace()` 读到的那个名字。
    ///
    /// 这条断言对着的是"读到的"与"要交付的"之间那一段：profile 覆盖、渲染脚本、
    /// values 改名，任何一处把名字挪了而另一处没挪，引导器就会去一个清单没写的
    /// 命名空间里建、等、删、读——每一处都退出 0，没有一处报错。
    #[test]
    fn every_rendered_profile_delivers_the_declared_namespace() {
        let declared = declared_namespace_in(&tree()).unwrap();
        assert!(!declared.trim().is_empty(), "声明的命名空间是空串");
        // 预渲染目录不提交：读之前现场生成。
        let root = rendered_root();
        let mut checked = 0;
        let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
            .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        entries.sort();
        for dir in entries {
            let mut found: Vec<(std::path::PathBuf, String)> = Vec::new();
            for file in std::fs::read_dir(&dir).unwrap() {
                let path = file.unwrap().path();
                if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                if let Some(name) = namespace_declared_in(&text).unwrap() {
                    found.push((path, name));
                }
            }
            assert_eq!(
                found.len(),
                1,
                "{} 里应当恰好声明一个 Namespace：{found:?}",
                dir.display()
            );
            assert_eq!(
                found[0].1,
                declared,
                "{} 交付的命名空间与 chart 的 global.namespace 不一致",
                dir.display()
            );
            checked += 1;
        }
        assert_eq!(checked, 3, "三套 profile 都要核对，实际核对了 {checked} 套");
    }

    /// profile 覆盖不许改命名空间：管理计划在集群存在之前用 chart 的默认值生成，
    /// 某个 profile 一旦在这里覆盖，计划与真正交付的对象就会落在两个命名空间里。
    #[test]
    fn no_profile_overrides_the_declared_namespace() {
        let root = tree().join("deploy/helm/cogneva/profiles");
        let mut seen = 0;
        for entry in std::fs::read_dir(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let parsed: serde_json::Value = serde_yaml::from_str(&text)
                .unwrap_or_else(|e| panic!("{} 不是可读的 YAML: {e}", path.display()));
            assert!(
                parsed.pointer("/global/namespace").is_none(),
                "{} 覆盖了 global.namespace：管理计划读的是 chart 默认值，覆盖之后计划与\
                 交付会分叉",
                path.display()
            );
            seen += 1;
        }
        assert_eq!(seen, 3, "三套 profile 都要核对，实际核对了 {seen} 套");
    }

    /// 多文档一次读：只认 Namespace 那一条。别的 kind 带的 `namespace:` 是对象落在
    /// 哪里，不是这套部署的落点。
    #[test]
    fn the_namespace_is_read_from_the_namespace_object_only() {
        let text =
            "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: c\n  namespace: elsewhere\n\
                    ---\napiVersion: v1\nkind: Namespace\nmetadata:\n  name: landed\n";
        assert_eq!(
            namespace_declared_in(text).unwrap().as_deref(),
            Some("landed")
        );
        assert_eq!(
            namespace_declared_in("apiVersion: v1\nkind: Service\nmetadata:\n  name: s\n").unwrap(),
            None
        );
    }

    /// 分发器清单是引导器唯一一份运行时替换的 YAML 模板。它的命名空间也必须是
    /// 占位符：模板里留着字面量时，`-n <declared>` 的那些命令与 `kubectl apply`
    /// 建出来的对象会分处两个命名空间，而分发器照样启动、只是永远等不到那个 Pod。
    #[test]
    fn the_distributor_template_leaves_the_namespace_to_the_installer() {
        let template = include_str!("../../../deploy/k8s/image-distributor.yaml");
        let declared = declared_namespace_in(&tree()).unwrap();
        let literal = format!("namespace: {declared}");
        assert!(
            !template.lines().any(|l| l.trim().starts_with(&literal)),
            "分发器模板里写着 `{literal}`：这份模板由引导器渲染，命名空间要留占位符"
        );
        assert!(
            template.contains("namespace: __NAMESPACE__"),
            "分发器模板没有 `__NAMESPACE__` 占位符"
        );
    }
}

#[cfg(test)]
mod profile_tests {
    use super::Profile;
    use crate::checkout::{rendered_root, repo_root};

    /// 名字的判据不在这里手抄一份：从磁盘上把 renderer 真正产出的三处读出来，
    /// 与代码里那一份比较。改 profile 文件、改渲染目录、改 render-deploy.sh 的
    /// PROFILES 而没改代码，这条会红——否则元启动会拿着一个没人产出过的目录名
    /// 去找渲染产物，读到的空和「没渲染过」区分不开。
    #[test]
    fn the_declared_profile_names_are_the_ones_on_disk() {
        let root = repo_root();
        let mut declared: Vec<&str> = cogneva_bootstrap::PROFILE_NAMES.to_vec();
        declared.sort_unstable();

        let chart_profiles = root.join("deploy/helm/cogneva/profiles");
        let mut on_chart: Vec<String> = std::fs::read_dir(&chart_profiles)
            .unwrap_or_else(|e| panic!("{}: {e}", chart_profiles.display()))
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if path.extension()? != "yaml" {
                    return None;
                }
                Some(path.file_stem()?.to_string_lossy().into_owned())
            })
            .collect();
        on_chart.sort_unstable();
        assert_eq!(
            on_chart, declared,
            "Helm profile 文件名与代码里的名字不一致"
        );

        let rendered = rendered_root();
        let mut on_rendered: Vec<String> = std::fs::read_dir(&rendered)
            .unwrap_or_else(|e| panic!("{}: {e}", rendered.display()))
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if !path.is_dir() {
                    return None;
                }
                Some(path.file_name()?.to_string_lossy().into_owned())
            })
            .collect();
        on_rendered.sort_unstable();
        assert_eq!(
            on_rendered, declared,
            "渲染目录名与代码里的名字不一致：目录是按 chart 的 profile 现场生成的，差的那一个就是代码里多写或漏写的名字"
        );

        // 脚本的 profile 集合现在是从目录里读出来的，所以这里判的不是「两份名单一样」，
        // 而是「脚本读的就是上面刚核过的那个目录」——脚本里再写一份名单，正是新 profile
        // 文件存在、却没有任何东西去渲染它的那个形状，也是唯一能与上面两条断言对不上的形状。
        let script = root.join("deploy/scripts/render-deploy.sh");
        let text = std::fs::read_to_string(&script)
            .unwrap_or_else(|e| panic!("{}: {e}", script.display()));
        let assignment = |name: &str| -> String {
            text.lines()
                .find_map(|line| {
                    let rest = line.trim().strip_prefix(&format!("{name}="))?;
                    Some(rest.trim().trim_matches('"').to_string())
                })
                .unwrap_or_else(|| panic!("render-deploy.sh 里找不到 {name}= 这一行"))
        };
        assert!(
            assignment("CHART_DIR").ends_with("/deploy/helm/cogneva"),
            "render-deploy.sh 的 CHART_DIR 不再指向 deploy/helm/cogneva：{}",
            assignment("CHART_DIR")
        );
        assert_eq!(
            assignment("PROFILES_DIR"),
            "$CHART_DIR/profiles",
            "render-deploy.sh 的 PROFILE 集合既然是从目录读的，这个目录就必须是上面刚核过的那个"
        );
        assert_eq!(
            assignment("PROFILES"),
            "()",
            "render-deploy.sh 的 PROFILES 又变回一份写死的名单了：新加的 profile 不会渲染、\
             不会有产物树、也没有任何判据去读它，而这一切读起来都只是「这个 profile 不存在」"
        );
        assert!(
            text.contains("for profile_file in \"$PROFILES_DIR\"/*.yaml"),
            "render-deploy.sh 不再从 $PROFILES_DIR/*.yaml 列举 profile"
        );
    }

    /// 计划里的分支名和渲染目录名是同一个字面量：驱动决策的那条分支序列化出来，
    /// 必须正好是它要去读的目录。
    #[test]
    fn a_plan_branch_serializes_to_the_directory_it_reads() {
        use cogneva_bootstrap::PlanBranch;
        let pairs = [
            (PlanBranch::K3sSingle, Profile::K3sSingle),
            (PlanBranch::K3sMulti, Profile::K3sMulti),
            (PlanBranch::K8sStandard, Profile::K8sStandard),
        ];
        for (branch, profile) in pairs {
            let wire = serde_json::to_string(&branch).expect("branch serializes");
            assert_eq!(
                wire,
                format!("\"{}\"", profile.dir_name()),
                "{branch:?} 的序列化名与它要读的目录对不上"
            );
            assert_eq!(PlanBranch::from_name(profile.dir_name()), Some(branch));
        }
    }

    #[test]
    fn version_lt_compares_semver_segments() {
        assert!(super::version_lt("0.5.7", "0.5.8"));
        assert!(super::version_lt("0.5.7", "0.6.0"));
        assert!(super::version_lt("0.5.7", "1.0.0"));
        assert!(!super::version_lt("0.5.7", "0.5.7"));
        assert!(!super::version_lt("0.5.8", "0.5.7"));
        // 段数不齐补 0、非数字后缀按 0 处理
        assert!(super::version_lt("0.5", "0.5.1"));
        assert!(super::version_lt("0.5.7", "0.6.0-rc1"));
    }

    #[test]
    fn the_cluster_waits_by_evidence_and_not_by_the_clock() {
        // 旧形状是「30 拍 × 2 秒 = 一分钟的墙」与「60 拍 × 5 秒 = 五分钟的墙」。实测
        // 这台 4 核机器上 k3s 从起服务到答话用了一分多钟，第一道墙把一次本来会自己
        // 好的装机判成了失败（`K3s 安装后集群未就绪` 之后一分钟节点才 Ready）。
        // 现在两处都走 `declared_wall`：申报工期只说话，收尾只认直接证据（unit 说
        // failed / apiserver 答话 / 节点齐了）。等待的对象是集群本身，所以按源码判。
        const SRC: &str = include_str!("main.rs");
        // 判针从两段拼出来：整串写在测试里，`include_str!` 会把测试自己也读进来，
        // 于是测试永远看见自己要禁的那个词。
        let gone = [
            format!("{}{}", "KUBECONFIG_READY", "_ATTEMPTS"),
            format!("{}{}", "NODES_READY", "_ATTEMPTS"),
        ];
        for gone in &gone {
            assert!(!SRC.contains(gone.as_str()), "按钟收尾的旧形状还在: {gone}");
        }
        // 三处等待（K3s 答话、节点齐、工作负载滚动）走同一条控制律：一处抄一份，
        // 就会有一处在某一版起悄悄换回「等满多久就判失败」。
        // 这两处等的是集群自己说的话；它们不许再长出任何时长参数来。
        let by_evidence = SRC.matches("wait_for_evidence(").count();
        assert!(
            by_evidence >= 3,
            "按证据等待的调用只剩 {by_evidence} 处（定义一处 + 两处调用）"
        );
        for kept in ["wait_for_evidence", "K3sSettle", "NodesSettle"] {
            assert!(SRC.contains(kept), "按证据等待的入口不见了: {kept}");
        }
    }

    // 交付清单只内嵌进 Linux 目标（build.rs 按目标平台判）：别的平台上的二进制
    // 本来就不往集群里投这一份，问它「嵌没嵌」问的是一个不存在的承诺。
    #[cfg(target_os = "linux")]
    #[test]
    fn embedded_assets_cover_apply_and_helm_inputs() {
        let assets: Vec<&str> = super::embedded_assets::EMBEDDED_ASSETS
            .iter()
            .map(|(p, _)| *p)
            .collect();
        for required in [
            "deploy/scripts/init-secrets.sh",
            "deploy/helm/cogneva/Chart.yaml",
            "deploy/helm/cogneva/values.yaml",
            "deploy/helm/cogneva/profiles/k3s-single.yaml",
            "deploy/helm/cogneva/templates/secret.yaml",
            "deploy/rendered/k3s-single/00-namespace-cogneva.yaml",
            "deploy/rendered/k3s-single/41-deployment-cogneva.yaml",
            "deploy/rendered/k3s-multi/20-persistentvolumeclaim-cogneva-git-remote-pvc.yaml",
            "deploy/rendered/k8s-standard/60-ingress-cogneva.yaml",
        ] {
            assert!(assets.contains(&required), "内嵌资产缺失: {required}");
        }
        // 每个 profile 的渲染产物必须成套（38/39/37 量级，这里只断言下限防漏嵌）。
        // 形态的集合从树里读：写死三个名字，新增的那一种漏嵌了也没人问——它不在
        // 名单里，而「不在名单里」与「嵌齐了」在这里读起来一样。
        let rendered = rendered_root();
        let mut profiles: Vec<String> = std::fs::read_dir(&rendered)
            .unwrap_or_else(|e| panic!("{}: {e}", rendered.display()))
            .map(|entry| entry.expect("readable entry").path())
            .filter(|path| path.is_dir())
            .filter_map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().to_string())
            })
            .collect();
        profiles.sort();
        assert!(
            !profiles.is_empty(),
            "{} 下一个形态目录都没有——这一趟什么都没验",
            rendered.display()
        );
        for profile in &profiles {
            let n = assets
                .iter()
                .filter(|p| p.starts_with(&format!("deploy/rendered/{profile}/")))
                .count();
            assert!(n >= 30, "profile {profile} 内嵌清单数异常: {n}");
        }
    }

    #[test]
    fn materialized_assets_are_readable() {
        let dir = super::materialize_assets().expect("资产解包成功");
        assert!(dir.join("deploy/scripts/init-secrets.sh").is_file());
        assert!(dir.join("deploy/helm/cogneva/Chart.yaml").is_file());
        // 交付清单只内嵌进 Linux 目标，与上面那条断言同一个理由。
        if cfg!(target_os = "linux") {
            assert!(dir
                .join("deploy/rendered/k3s-single/00-namespace-cogneva.yaml")
                .is_file());
        }
    }

    #[test]
    fn registries_yaml_covers_every_registry_the_charts_pull_from() {
        let y = super::k3s_registries_yaml();
        // 只镜像 docker.io 时，kube-prometheus-stack 的 kube-state-metrics
        // （registry.k8s.io）在受限网络里会一直 ImagePullBackOff 到 --wait 超时。
        for registry in ["docker.io", "registry.k8s.io", "quay.io"] {
            assert!(
                y.contains(&format!("  {registry}:\n")),
                "registries.yaml 缺 {registry} 段: {y}"
            );
        }
        assert!(y.contains("k8s-gcr.m.daocloud.io"), "缺 k8s.io 镜像站: {y}");
        assert!(y.contains("quay.m.daocloud.io"), "缺 quay 镜像站: {y}");
    }

    #[test]
    fn cn_mirror_image_rewrite_rules() {
        let m = "docker.m.daocloud.io";
        // docker hub 官方镜像补 library/
        assert_eq!(
            super::cn_mirror_image("postgres:16-alpine", m),
            "docker.m.daocloud.io/library/postgres:16-alpine"
        );
        // docker hub 用户镜像（首段无点）直接加前缀，tag 原样保留
        assert_eq!(
            super::cn_mirror_image("qdrant/qdrant:v1.13.4", m),
            "docker.m.daocloud.io/qdrant/qdrant:v1.13.4"
        );
        // 显式写出的 docker.io 前缀不能再带进镜像站路径：2026-11-19 真机实测
        // `docker.m.daocloud.io/docker.io/unclecode/crawl4ai` 被镜像站拒绝
        assert_eq!(
            super::cn_mirror_image("docker.io/unclecode/crawl4ai:0.7.4", m),
            "docker.m.daocloud.io/unclecode/crawl4ai:0.7.4"
        );
        assert_eq!(
            super::cn_mirror_image("index.docker.io/postgres:16-alpine", m),
            "docker.m.daocloud.io/library/postgres:16-alpine"
        );
        // quay.io 固定走南大 quay 站（daocloud 系未收录 buildah）
        assert_eq!(
            super::cn_mirror_image("quay.io/buildah/stable:latest", m),
            "quay.nju.edu.cn/buildah/stable:latest"
        );
    }

    #[test]
    fn cn_seed_mirror_list_is_reordered_not_collapsed() {
        let gh = super::GIT_MIRROR_GITHUB;
        let gt = super::GIT_MIRROR_GITEE;
        // 两个镜像都在：倒序，不能把 GitHub 那条吞掉
        assert_eq!(
            super::prefer_gitee_seed_mirrors(&format!("[{gh}, {gt}]")),
            format!("[{gt}, {gh}]")
        );
        // 同一 URL 出现多次也要成对交换，且结果都是合法地址
        assert_eq!(
            super::prefer_gitee_seed_mirrors(&format!("{gh}|{gh}|{gt}")),
            format!("{gt}|{gt}|{gh}")
        );
        // 只列了一个镜像：退化成直接替换，与旧行为一致
        assert_eq!(super::prefer_gitee_seed_mirrors(gh), gt);
        assert_eq!(super::prefer_gitee_seed_mirrors(gt), gt);
        // 与 seed 无关的文本原样保留
        assert_eq!(
            super::prefer_gitee_seed_mirrors("kind: Deployment"),
            "kind: Deployment"
        );
    }
}

#[cfg(test)]
mod install_claim_tests {
    use super::claim_declaration;
    use cog_core::claim_footprint::quantity_bytes;

    #[test]
    fn claim_declaration_only_matches_volume_claims() {
        let pvc = "kind: PersistentVolumeClaim\nmetadata:\n  name: cogneva-data-pvc\nspec:\n  resources:\n    requests:\n      storage: 24Gi\n";
        assert_eq!(
            claim_declaration(pvc),
            Some(("cogneva-data-pvc".to_string(), Some("24Gi".to_string())))
        );
        // 声明里没写 requests.storage（目录型卷）：仍算卷声明，量是 None
        let bare = "kind: PersistentVolumeClaim\nmetadata:\n  name: p\nspec: {}\n";
        assert_eq!(claim_declaration(bare), Some(("p".to_string(), None)));
        // 非卷声明与解析不了的文本都不认，留在 apply 输入集合里
        let deploy = "kind: Deployment\nmetadata:\n  name: cogneva\nspec: {}\n";
        assert_eq!(claim_declaration(deploy), None);
        assert_eq!(claim_declaration("kind: [unclosed"), None);
    }

    /// 安装期报差异的判据：API 规范化后的等价值不算差异，声明量真的不同才算。
    #[test]
    fn claim_size_comparison_ignores_representation_and_keeps_real_diffs() {
        // 同一份量的两种写法（清单写 5Gi、API 规范化成字节数）不算差异
        assert_eq!(quantity_bytes("5Gi"), quantity_bytes("5368709120"));
        assert_eq!(quantity_bytes("24Gi"), quantity_bytes("24Gi"));
        // 真实事故形态：声明比在用值小（源码卷 10Gi vs 在用 57Gi）与大（72Gi vs 10Gi）
        assert_ne!(quantity_bytes("10Gi"), quantity_bytes("57Gi"));
        assert_ne!(quantity_bytes("72Gi"), quantity_bytes("10Gi"));
        // 清单没声明量而在用有量 → 算差异，不能当成一致。这里比的是调用点那一步：
        // 声明侧先落成 `Option<f64>`，缺声明落成 `None`，与"在用有量"必然不等。
        assert_ne!(None.and_then(quantity_bytes), quantity_bytes("10Gi"));
    }
}

/// CN 网络适配表的门禁。三份输入必须覆盖同一组镜像：chart values.yaml（覆盖表的
/// 来源）、helm `--set` 表、清单文本替换表、以及**真正会被 apply 的渲染产物**。
///
/// 这一条的失效形态是**静默漏项**：漏掉的镜像在 CN 下走 docker.io 直连，失败点落在
/// 几十分钟后的镜像拉取超时上，与替换表毫无关联，排查时根本不会往这儿看。
#[cfg(test)]
mod cn_image_tests {
    use super::{
        cn_helm_image_overrides, cn_image_map, cn_mirror_image, collect_image_refs,
        is_in_cluster_image,
    };
    use std::path::{Path, PathBuf};

    pub(super) fn repo_file(rel: &str) -> PathBuf {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(rel)
    }

    fn chart_values() -> serde_yaml::Value {
        let path = repo_file("deploy/helm/cogneva/values.yaml");
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap())
            .unwrap_or_else(|e| panic!("解析 {} 失败: {e}", path.display()))
    }

    /// values.yaml 里的公开镜像一个都不能漏，集群内 registry 引用一个都不能动。
    #[test]
    fn every_public_image_is_overridden_and_in_cluster_refs_are_not() {
        let values = chart_values();
        let mut refs = Vec::new();
        collect_image_refs(&values, "", &mut refs);
        let public: Vec<&(String, String)> = refs
            .iter()
            .filter(|(_, r)| !is_in_cluster_image(r))
            .collect();
        // 遍历自身要有效：values 被重构成另一种形态、walk 静默退化成空表时这里红
        assert!(
            public.len() >= 7,
            "values.yaml 只遍历到 {} 个公开镜像（共 {} 条镜像字段）: {refs:?}",
            public.len(),
            refs.len()
        );
        let overrides = cn_helm_image_overrides(&values, "MIRROR");
        for (path, reference) in &public {
            assert!(
                overrides.iter().any(|(k, _)| k == path),
                "镜像 {reference}（{path}）没有进 CN 覆盖表"
            );
        }
        // 上一版手写清单漏掉的两个后端镜像（这两个都真会走 docker.io 直连）
        for path in ["backends.meilisearch.image", "backends.seaweedfs.image"] {
            assert!(
                overrides.iter().any(|(k, _)| k == path),
                "{path} 缺 CN 覆盖"
            );
        }
        // 集群内 registry（localhost:30500/cogneva）遍历得到但绝不覆盖
        assert!(refs.iter().any(|(k, _)| k == "image.repository"));
        assert!(overrides.iter().all(|(k, _)| k != "image.repository"));
        assert!(overrides.iter().all(|(_, v)| !v.contains("localhost")));
    }

    /// 文本替换表与 `--set` 表同源：同一批引用、同一个镜像站前缀。
    #[test]
    fn text_map_and_set_map_agree() {
        let values = chart_values();
        let set = cn_helm_image_overrides(&values, "MIRROR");
        let text = cn_image_map(&values, "MIRROR");
        let mut refs = Vec::new();
        collect_image_refs(&values, "", &mut refs);
        for (_, reference) in refs.iter().filter(|(_, r)| !is_in_cluster_image(r)) {
            let mirrored = cn_mirror_image(reference, "MIRROR");
            assert!(
                text.contains(&(format!("image: {reference}"), format!("image: {mirrored}"))),
                "文本替换表缺 {reference} → {mirrored}"
            );
            assert!(set.iter().any(|(_, v)| v == &mirrored));
        }
        assert_eq!(text.len(), set.len(), "两张表的镜像条数应一致");
    }

    /// 端到端：**真正会被 apply 的**渲染产物里，每个公开镜像都要能被替换表认出来。
    /// 这条读的是产出物而不是 values.yaml，所以它同时守着"清单里出现了 values.yaml
    /// 没登记的镜像"这种漏法。
    #[test]
    fn rendered_manifests_reference_no_uncovered_public_image() {
        let text = cn_image_map(&chart_values(), "MIRROR");
        let covered: Vec<String> = text.into_iter().map(|(from, _)| from).collect();
        let mut checked = 0;
        for file in deployed_manifests() {
            let content = std::fs::read_to_string(&file).unwrap();
            for line in content.lines() {
                let Some(rest) = line.trim().strip_prefix("image: ") else {
                    continue;
                };
                let reference = rest.trim().trim_matches('"');
                if is_in_cluster_image(reference) {
                    continue;
                }
                checked += 1;
                assert!(
                    covered.contains(&format!("image: {reference}")),
                    "{} 引用 {reference}，但它不在 CN 替换表里（CN 下这条会走 docker.io 直连）",
                    file.display()
                );
            }
        }
        assert!(
            checked >= 5,
            "只扫到 {checked} 条公开镜像引用，扫描路径疑似失效"
        );
    }

    /// cogneva 交付面（chart 渲染产物 + 集群静态清单）下的全部 YAML。
    /// 观测栈（`deploy/k3s/observability/`）不在其中：它有独立安装脚本与生命周期，
    /// 镜像地址由它自己处理。
    fn deployed_manifests() -> Vec<PathBuf> {
        let mut files = Vec::new();
        // 预渲染那一半由 chart 现场生成，读之前先让它就位。
        let _ = crate::checkout::rendered_root();
        for dir in ["deploy/rendered", "deploy/k3s"] {
            let root = repo_file(dir);
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str()) == Some("observability") {
                        continue;
                    }
                    collect_yaml(&path, &mut files);
                } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    files.push(path);
                }
            }
        }
        assert!(!files.is_empty(), "未找到任何交付清单，路径解析有误");
        files
    }

    fn collect_yaml(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_yaml(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                out.push(path);
            }
        }
    }

    /// 集群内 registry 判据本身：`registry:2` 的 `:2` 是 tag 不是端口。
    #[test]
    fn in_cluster_predicate_reads_a_port_not_a_tag() {
        assert!(is_in_cluster_image("localhost:30500/cogneva:local"));
        assert!(is_in_cluster_image("127.0.0.1:5000/x/y:1"));
        assert!(!is_in_cluster_image("registry:2"));
        assert!(!is_in_cluster_image("postgres:16-alpine"));
        assert!(!is_in_cluster_image("quay.io/buildah/stable:latest"));
        assert!(!is_in_cluster_image("qdrant/qdrant:v1.13.4"));
        assert!(!is_in_cluster_image("getmeili/meilisearch:v1.10.3"));
    }

    /// helm 归属补标的 JSON 必须带齐三件套：键名打错 helm 一样拒，而报错只会说
    /// "归属校验失败"，与真正的错因（键名拼错）隔着好几层。
    #[test]
    fn helm_ownership_patch_carries_the_three_marks() {
        let patch: serde_json::Value =
            serde_json::from_str(&super::helm_ownership_patch("cogneva"))
                .expect("补标 JSON 不可解析");
        let meta = &patch["metadata"];
        assert_eq!(meta["labels"]["app.kubernetes.io/managed-by"], "Helm");
        assert_eq!(meta["annotations"]["meta.helm.sh/release-name"], "cogneva");
        assert_eq!(
            meta["annotations"]["meta.helm.sh/release-namespace"],
            "cogneva"
        );
    }

    /// 补标清单必须把渲染文本里**每个带 kind/name 的文档**都读出来，且 kind 与
    /// kubectl 的拼法一致（小写）：漏一个就少补一个对象，而少补的那一个正是
    /// helm 升级会拒绝接管的那个——报错只说"归属校验失败"，指不到这里。
    #[test]
    fn rendered_object_ids_reads_every_document_kind_and_name() {
        let manifest = "---\napiVersion: v1\nkind: Namespace\nmetadata:\n  name: cogneva\n---\napiVersion: networking.k8s.io/v1\nkind: NetworkPolicy\nmetadata:\n  name: cogneva-sandbox-executor-egress\n  namespace: cogneva\n---\n# 只有注释的文档：跳过，不是失败\n---\napiVersion: v1\nkind: Service\nmetadata:\n  labels:\n    app: x\n";
        let ids = super::rendered_object_ids(manifest).expect("读得出每个文档");
        assert!(ids.contains(&"namespace/cogneva".to_string()), "{ids:?}");
        assert!(
            ids.contains(&"networkpolicy/cogneva-sandbox-executor-egress".to_string()),
            "{ids:?}"
        );
        // 没有 metadata.name 的文档读不出对象身份，跳过而不是猜一个。
        assert_eq!(ids.len(), 2, "只有两个文档有名字：{ids:?}");
    }
}

#[cfg(test)]
mod install_trace_tests {
    use super::cn_image_tests::repo_file;
    use super::{first_cogneva_trace, TRACE_KINDS};
    use serde::Deserialize;

    /// 发布树里出现、但**不能**这样读的种类：集群级对象与不是 k8s 对象的清单文件。
    ///
    /// 集群级对象不是「读不到」，而是「读出来不是这一命名空间的」：`-n cogneva` 对
    /// ClusterRole / ClusterRoleBinding 不起作用，命令会把 `cluster-admin`、
    /// `system:*` 与别的软件装的权限一并印出来——探针按「有没有输出」判痕迹，于是
    /// **任何一台崭新的集群都会被读成已经装过 cogneva**，投递永远停在 apply，拿不到
    /// helm 的升级与回滚管理。所以它们既不能进 TRACE_KINDS，也不能只是"没登记就跳过"：
    /// 交付了就必须在这张表上写明理由，这张表本身就是判据。
    const NOT_NAMESPACED: [&str; 5] = [
        "Namespace",
        "StorageClass",
        "Kustomization",
        "ClusterRole",
        "ClusterRoleBinding",
    ];

    /// 交付了、`kubectl get` 也读得到、但**仍然不进痕迹探测面**的种类：CRD 支持的
    /// 第三方对象。
    ///
    /// 探针把 `TRACE_KINDS` 拼成**一条** `kubectl get` 一次读回来，判据是整条命令的
    /// 退出码。只要其中一个种类的 CRD 在目标集群不存在（装 nginx 的集群上没有 traefik
    /// 的 `Middleware`，装 traefik 的集群上没有 nginx 的 `Ingress` 之外的 CRD，方向对称），
    /// 这条命令就非零退出，于是**一个已经有 cogneva 对象的命名空间被读成绿地**——
    /// 正是这个探针要防的那件事。这类对象由 apply 自己交付，缺 CRD 时 apply 当场报错，
    /// 不需要探针替它兜底。
    const CRD_BACKED_NOT_PROBED: [&str; 1] = ["Middleware"];

    /// 安装时才生成、因此不在发布树里的痕迹种类。
    const GENERATED_AT_INSTALL: [&str; 1] = ["secret"];

    /// 发布树里每个文档的 kind。`deploy/k3s/` 按 kustomization 的 `resources` 列
    /// （那份清单就是 `kubectl apply -k` 交付的对象集，目录里其余 yaml 是 values
    /// 之类不交付的文件），外加 bootstrap 自己 apply 的镜像分发器清单。
    fn delivered_kinds() -> Vec<String> {
        let kustomization =
            std::fs::read_to_string(repo_file("deploy/k3s/kustomization.yaml")).unwrap();
        let manifest: serde_yaml::Value =
            serde_yaml::from_str(&kustomization).expect("kustomization.yaml 不可解析");
        let files = manifest["resources"]
            .as_sequence()
            .expect("kustomization 没有 resources 列表")
            .iter()
            .map(|f| format!("deploy/k3s/{}", f.as_str().expect("resources 里不是文件名")))
            .chain(["deploy/k8s/image-distributor.yaml".to_string()]);

        let mut kinds = Vec::new();
        for rel in files {
            let text = std::fs::read_to_string(repo_file(&rel))
                .unwrap_or_else(|e| panic!("读不到 {rel}: {e}"));
            for document in serde_yaml::Deserializer::from_str(&text) {
                let doc = serde_yaml::Value::deserialize(document)
                    .unwrap_or_else(|e| panic!("{rel} 的文档不可解析: {e}"));
                if let Some(kind) = doc.get("kind").and_then(|k| k.as_str()) {
                    kinds.push(kind.to_string());
                }
            }
        }
        kinds
    }

    /// 痕迹探测面必须与发布树对齐。少一种，装到一半只剩那种对象的集群就会被读成
    /// 绿地，于是 helm install 去撞已存在的资源；多一种不交付的，就是一次永远命不
    /// 中的 kubectl（手写名单里的 `statefulset/cogneva-postgres` 正是这么烂掉的：
    /// 集群与仓库里都没有这个对象，真名是 `postgres`）。不交付的两类（集群级对象、
    /// CRD 支持的第三方对象）显式登记，理由写在各自常量上。
    #[test]
    fn the_trace_probe_covers_every_namespaced_kind_the_release_delivers() {
        let mut kinds = delivered_kinds();
        kinds.sort();
        kinds.dedup();
        assert!(
            kinds.len() > 5,
            "发布树只读出 {} 种对象，判据本身大概是瞎的",
            kinds.len()
        );

        for kind in &kinds {
            let noun = kind.to_ascii_lowercase();
            if NOT_NAMESPACED.contains(&kind.as_str())
                || CRD_BACKED_NOT_PROBED.contains(&kind.as_str())
            {
                assert!(
                    !TRACE_KINDS.contains(&noun.as_str()),
                    "{kind} 不进痕迹探测面，就不该出现在 TRACE_KINDS 里"
                );
                continue;
            }
            assert!(
                TRACE_KINDS.contains(&noun.as_str()),
                "发布树交付 {kind}，痕迹探测面里却没有它：装到一半只剩这种对象的集群会被读成绿地"
            );
        }
        for noun in TRACE_KINDS {
            assert_eq!(
                noun,
                noun.to_ascii_lowercase(),
                "痕迹探测面里的种类名是 kubectl 的键，必须全小写"
            );
            let delivered = kinds.iter().any(|k| k.eq_ignore_ascii_case(noun));
            assert!(
                delivered || GENERATED_AT_INSTALL.contains(&noun),
                "痕迹探测面探 {noun}，发布树里却没有任何清单交付它（安装时才生成的种类要显式登记）"
            );
        }
    }

    /// 钩子跑完就被清掉的对象，痕迹探测面再也看不见它。
    ///
    /// 发布树里有一种对象只在安装期跑一次（`db-role-bootstrap` 的 Job），它进了
    /// `TRACE_KINDS` 之后，「一个装好的集群还有没有 cogneva 的痕迹」就取决于这条钩子
    /// 收工时**不被删**。`hook-delete-policy: hook-succeeded` 是更常见的写法，也常被
    /// 当成「装完顺手清干净」——改成它的那一天，提示符会在每一个装好的集群上说「没有
    /// 痕迹」，投递判断整条反过来，而发布树、CI 与现网读数都不会红。
    ///
    /// 判的是预渲染产物：那是 apply 路径真正交给集群的字节。按**种类**认而不是按对象
    /// 名认，下一个只在安装期跑一次的钩子对象同样受这条约束；一条都没走到时也判红，
    /// 否则这条判据会随对象改名安静地变成空转。
    #[test]
    fn a_hook_the_trace_probe_covers_survives_its_own_success() {
        // 产物不进仓：这条判据读的就是「此刻 chart 渲染出来的字节」，读之前先让它就位。
        let rendered = crate::checkout::rendered_root();
        let mut judged = 0;
        let mut deleted = Vec::new();
        let mut profiles: Vec<std::path::PathBuf> = std::fs::read_dir(&rendered)
            .unwrap_or_else(|e| panic!("读不到 {}: {e}", rendered.display()))
            .map(|entry| entry.expect("rendered 下的目录项").path())
            .filter(|path| path.is_dir())
            .collect();
        profiles.sort();
        assert!(
            !profiles.is_empty(),
            "{} 下一个 profile 都没有",
            rendered.display()
        );
        for dir in profiles {
            let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
                .unwrap_or_else(|e| panic!("读不到 {}: {e}", dir.display()))
                .map(|entry| entry.expect("rendered 下的文件项").path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "yaml"))
                .collect();
            files.sort();
            for path in files {
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("读不到 {}: {e}", path.display()));
                for document in serde_yaml::Deserializer::from_str(&text) {
                    let doc = serde_yaml::Value::deserialize(document)
                        .unwrap_or_else(|e| panic!("{} 的文档不可解析: {e}", path.display()));
                    let Some(kind) = doc.get("kind").and_then(|k| k.as_str()) else {
                        continue;
                    };
                    let noun = kind.to_ascii_lowercase();
                    if !TRACE_KINDS.contains(&noun.as_str()) {
                        continue;
                    }
                    let metadata = doc.get("metadata");
                    let Some(annotations) = metadata
                        .and_then(|m| m.get("annotations"))
                        .and_then(|a| a.as_mapping())
                    else {
                        continue;
                    };
                    if !annotations.contains_key(serde_yaml::Value::from("helm.sh/hook")) {
                        continue;
                    }
                    judged += 1;
                    let policy = annotations
                        .get(serde_yaml::Value::from("helm.sh/hook-delete-policy"))
                        .and_then(|p| p.as_str())
                        .unwrap_or("");
                    if policy
                        .split(',')
                        .any(|word| word.trim() == "hook-succeeded")
                    {
                        let name = metadata
                            .and_then(|m| m.get("name"))
                            .and_then(|n| n.as_str())
                            .unwrap_or("<unnamed>");
                        deleted.push(format!("{}: {kind}/{name} = {policy}", path.display()));
                    }
                }
            }
        }
        assert!(
            judged > 0,
            "发布树里一个被探测面覆盖的钩子对象都没读到，这条判据在空转"
        );
        assert!(
            deleted.is_empty(),
            "这些钩子对象在成功之后被删掉，而痕迹探测面靠它们判断命名空间里有没有 cogneva：\
             装好的集群会被读成绿地，投递走到 helm install 去撞已有资源：{deleted:#?}"
        );
    }

    /// 读数里只有 Kubernetes 自建的那两样时必须报"没有痕迹"：报错了，绿地安装会
    /// 永远停在 apply 投递上、拿不到 helm 的升级与回滚管理。
    #[test]
    fn a_namespace_holding_only_kubernetes_own_objects_has_no_trace() {
        assert_eq!(first_cogneva_trace(""), None);
        assert_eq!(first_cogneva_trace("\n"), None);
        assert_eq!(
            first_cogneva_trace("serviceaccount/default\nconfigmap/kube-root-ca.crt\n"),
            None
        );
        assert_eq!(
            first_cogneva_trace("configmap/kube-root-ca.crt\ndeployment.apps/cogneva\n"),
            Some("deployment.apps/cogneva")
        );
        // 装到一半最常见的痕迹是密钥：发布树里没有它，安装时才生成。
        assert_eq!(
            first_cogneva_trace("secret/cogneva-secrets\n"),
            Some("secret/cogneva-secrets")
        );
    }
}

#[cfg(test)]
mod node_qos_wiring_tests {
    /// K3s reads `/etc/rancher/k3s/config.yaml` once, when the service first
    /// starts, so writing it after the install script is the same as never
    /// writing it: the node would come up with no reservation and no memory
    /// eviction threshold, and nothing on it would say so. The kubelet config
    /// directory is read on the same terms and once, so the drop-in that bounds
    /// the image store has to be there before that start too.
    #[test]
    fn the_node_qos_config_is_written_before_k3s_starts() {
        let src = include_str!("main.rs");
        for (path, write, start) in [
            (
                "async fn install_k3s(",
                "write_k3s_qos_config",
                "run_k3s_install_script",
            ),
            (
                "async fn install_k3s(",
                "write_k3s_kubelet_image_gc_dropin",
                "run_k3s_install_script",
            ),
        ] {
            let body = src
                .split(path)
                .nth(1)
                .unwrap_or_else(|| panic!("{path} 不在 main.rs 里"));
            let write_at = body
                .find(write)
                .unwrap_or_else(|| panic!("{path} 没有调用 {write}"));
            let start_at = body
                .find(start)
                .unwrap_or_else(|| panic!("{path} 没有调用 {start}"));
            assert!(
                write_at < start_at,
                "{path} 里 {write} 必须排在 {start} 之前（配置只在首启时被读一次）"
            );
        }
    }

    /// 脏页水位的写入在**已经有集群的宿主**上也必须够得着：安装路径一见到可用集群就
    /// 返回，它上面那一步从来没有机会跑。所以 `node-io` 子命令必须走同一套推导
    /// （`node_disk_io`）与同一个写入口（`write_node_io_sysctl_dropin`），而不是另写
    /// 一份——两份推导迟早会给出两个数，而盘上只有一个文件。
    #[test]
    fn the_node_io_subcommand_reuses_the_install_paths_derivation_and_write() {
        let src = include_str!("main.rs");
        let body = src
            .split("async fn node_io_subcommand(")
            .nth(1)
            .expect("node_io_subcommand 不在 main.rs 里")
            .split("/// Report the nodes whose allocatable")
            .next()
            .expect("node_io_subcommand 之后没有下一段");
        for call in [
            "node_io_reading_input()",
            "cogneva_bootstrap::node_disk_io(",
            "write_node_io_sysctl_dropin(",
        ] {
            assert!(body.contains(call), "node-io 没有走 {call}");
        }
        // 分派必须排在解包资产之前：那条路会写出一个工作目录，而只写一个系统文件的
        // 命令不该在宿主上留下别的东西。
        let main = src
            .split("async fn main()")
            .nth(1)
            .expect("main 不在 main.rs 里");
        let branch_at = main
            .find("node_io_subcommand().await")
            .expect("main 没有分派 node-io 子命令");
        let unpack_at = main
            .find("materialize_assets()")
            .expect("main 不再解包资产");
        assert!(
            branch_at < unpack_at,
            "node-io 的分派必须排在解包资产之前（否则它会留下一个工作目录）"
        );
    }

    /// 播种必须排在「等 registry Deployment 整体就绪」之前：那个 Deployment 里的
    /// volume-walker 边车 pin 的正是要播种的镜像，它拉得到镜像的前提是播种成功。
    /// 反过来写就是「等它拉到只有播种之后才存在的镜像」——2026-11-19 真机上
    /// 一轮就停在这里，日志只显示 registry 一直没就绪。
    #[test]
    fn the_registry_is_seeded_before_anything_waits_for_the_whole_deployment() {
        let src = include_str!("main.rs");
        let body = src
            .split("async fn seed_cluster_registry(")
            .nth(1)
            .expect("seed_cluster_registry 不在 main.rs 里")
            .split("/// 播种探针")
            .next()
            .expect("seed_cluster_registry 之后没有下一段");
        let seed_at = body
            .find("RegistrySeed {")
            .expect("seed_cluster_registry 没有走播种探针");
        let ready_at = body
            .find("wait_workload_ready(")
            .expect("seed_cluster_registry 不等 Deployment 就绪");
        assert!(
            seed_at < ready_at,
            "播种必须排在等 Deployment 就绪之前（边车 pin 的就是被播种的那个镜像）"
        );
    }

    /// kubespray 的节点配置是那次运行的输入：`host_vars` 必须在容器跑
    /// ansible-playbook 之前写好，事后写等于没写，节点会带着 kubespray 自己的
    /// 固定预留起来，要重跑 playbook 才会变。
    #[test]
    fn the_kubespray_qos_host_vars_are_written_before_the_playbook_runs() {
        let src = include_str!("kubespray.rs");
        let body = src
            .split("pub(crate) async fn run_kubespray(")
            .nth(1)
            .expect("run_kubespray 不在 kubespray.rs 里");
        let write_at = body
            .find("write_node_host_vars")
            .expect("run_kubespray 没有调用 write_node_host_vars");
        let run_at = body
            .find("ansible-playbook")
            .expect("run_kubespray 没有跑 ansible-playbook");
        assert!(
            write_at < run_at,
            "host_vars 必须排在 ansible-playbook 之前（它是那次运行的输入）"
        );
    }

    /// 读回节点的内存账要在集群起来之后：节点还没注册时读到的空集会被报成
    /// "读不到"，而那是流程位置的问题，不是节点的——这样一条告警本身就是假的。
    #[test]
    fn the_memory_readback_runs_after_the_cluster_is_ready() {
        let src = include_str!("main.rs");
        let body = src
            .split("async fn main()")
            .nth(1)
            .expect("main 不在 main.rs 里");
        let read_at = body
            .find("warn_if_nodes_hold_back_nothing().await")
            .expect("main 没有读回节点的内存账");
        let ready_at = body
            .find("wait_ready(&namespace).await")
            .expect("main 没有等待工作负载就绪");
        assert!(
            ready_at < read_at,
            "内存账的读回必须排在 wait_ready 之后（否则节点还没注册）"
        );
    }
}

#[cfg(test)]
mod delivery_fallback_tests {
    use super::*;

    /// 判据拿 2026-11-19 真机上 helm 的原话当样本：只有 release Secret 自己超限
    /// 才换轨。换成别的 helm 错（比如对象已存在）不换——那条错 apply 也救不了，
    /// 换了只会把同一条错再报一次、还多一层掩盖。
    #[test]
    fn only_an_oversized_release_secret_moves_the_delivery_to_apply() {
        let oversized =
            "Error: create: failed to create: Secret \"sh.helm.release.v1.cogneva.v1\" \
                         is invalid: data: Too long: may not be more than 1048576 bytes";
        assert!(helm_release_exceeds_object_limit(oversized));
        for other in [
            "Error: UPGRADE FAILED: rendered manifests contain a resource that already exists",
            "Error: INSTALLATION FAILED: unable to build kubernetes objects: error validating \"\": error validating data: apiVersion not set",
            "Error: create: failed to create: ConfigMap \"cogneva-json\" is invalid: data: Too long: may not be more than 1048576 bytes",
        ] {
            assert!(
                !helm_release_exceeds_object_limit(other),
                "不该为这条换轨: {other}"
            );
        }
    }
}

#[cfg(test)]
mod kubeconfig_adoption_tests {
    use super::*;

    /// 判据是一张表：谁指定了就不动谁；没人指定时文件在才指。
    /// 反着来会安静地读错集群——环境给了 A 集群的配置，引导器却去读本机 B 的。
    #[test]
    fn the_k3s_kubeconfig_is_adopted_only_when_nobody_pointed_at_one() {
        let cases = [
            (Some("/etc/kubectl/other.yaml"), true, false),
            (Some("/etc/kubectl/other.yaml"), false, false),
            (Some(""), true, true),
            (Some("   "), true, true),
            (Some(""), false, false),
            (None, true, true),
            (None, false, false),
        ];
        for (explicit, k3s_file, expected) in cases {
            assert_eq!(
                should_adopt_k3s_kubeconfig(explicit, k3s_file),
                expected,
                "explicit={explicit:?} k3s_file={k3s_file}"
            );
        }
    }

    /// 指到 K3s 那份之后，标准位置的那份副本仍要落：操作者自己在 shell 里敲
    /// kubectl 时不会带上引导器的环境变量，跳过落位等于把集群从他们眼前藏起来。
    #[test]
    fn an_adopted_kubeconfig_is_still_landed_at_the_standard_path() {
        let src = include_str!("main.rs");
        let body = src
            .split("fn write_kubeconfig()")
            .nth(1)
            .expect("write_kubeconfig 不在 main.rs 里")
            .split("/// 当前用户的家目录")
            .next()
            .expect("write_kubeconfig 之后没有下一段");
        assert!(
            body.contains("!KUBECONFIG_ADOPTED"),
            "write_kubeconfig 把「引导器自己指的」当成了「操作者指定的」，会跳过落位"
        );
        assert!(
            body.contains("K3S_KUBECONFIG"),
            "write_kubeconfig 又硬写了一份 kubeconfig 路径"
        );
    }

    /// 定位置必须排在任何读集群的步骤之前：`governance` 不装集群、直接 apply，
    /// 它读不到位置就会把「集群在，只是没人告诉 kubectl 去哪找」报成「不是 K3s」。
    #[test]
    fn the_kubeconfig_is_adopted_before_the_first_cluster_read() {
        let src = include_str!("main.rs");
        let main = src
            .split("async fn main()")
            .nth(1)
            .expect("main 不在 main.rs 里");
        let adopt_at = main
            .find("adopt_k3s_kubeconfig();")
            .expect("main 没有把 kubeconfig 的位置定下来");
        for later in ["governance_subcommand().await", "install_k3s("] {
            let at = main
                .find(later)
                .unwrap_or_else(|| panic!("main 没有调用 {later}"));
            assert!(adopt_at < at, "adopt_k3s_kubeconfig 必须排在 {later} 之前");
        }
    }
}

#[cfg(test)]
mod ingress_preflight_tests {
    /// 环境变量是进程级的：会改 PATH/落点的测试必须串行，否则一条把另一条的桩
    /// 目录换掉，并发测试会变成偶发失败。
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    use super::*;

    /// 声明的 IngressClass 按**对象内容**读，不按文件名读：渲染产物叫
    /// `60-ingress-cogneva.yaml`、deploy/k3s 静态清单叫 `ingress.yaml`，两套命名
    /// 都可能变，文件名不是判据面。
    #[test]
    fn the_declared_ingress_class_is_read_from_the_object_not_the_filename() {
        let dir =
            std::env::temp_dir().join(format!("cogneva-ingress-class-{}", std::process::id()));
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        // 名字像 ingress 但没有 Ingress 对象。
        std::fs::write(
            dir.join("00-ingress-cogneva.yaml"),
            "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: decoy\n",
        )
        .unwrap();
        // 名字完全不像 ingress，却真的带着 Ingress（前面还有一份非对象文档）。
        std::fs::write(
            dir.join("zz-whatever.yaml"),
            "apiVersion: v1\nitems: []\n---\napiVersion: networking.k8s.io/v1\n\
             kind: Ingress\nmetadata:\n  name: cogneva\nspec:\n  ingressClassName: traefik\n",
        )
        .unwrap();
        assert_eq!(
            declared_ingress_class(&dir).unwrap().as_deref(),
            Some("traefik")
        );

        // 清单里没有 Ingress（`ingress.enabled=false`）⇒ 没有前门可校验。
        std::fs::remove_file(dir.join("zz-whatever.yaml")).unwrap();
        assert_eq!(declared_ingress_class(&dir).unwrap(), None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 前门校验必须排在**两个投递路径之前**：下发完了再校验等于没校验，那时
    /// ingress 已经躺在集群里没人认领了。
    #[test]
    fn the_ingress_class_check_runs_before_delivery() {
        let src = include_str!("main.rs");
        let body = src
            .split("async fn deploy_manifests(")
            .nth(1)
            .expect("deploy_manifests 不在 main.rs 里");
        let check_at = body
            .find("ensure_ingress_class_serves(profile).await")
            .expect("deploy_manifests 没有做前门校验");
        for delivery in [
            "deploy_via_apply(profile, namespace)",
            "deploy_via_helm(profile, namespace)",
        ] {
            let at = body
                .find(delivery)
                .unwrap_or_else(|| panic!("deploy_manifests 没有调用 {delivery}"));
            assert!(
                check_at < at,
                "前门校验必须排在 {delivery} 之前（下发之后再校验，ingress 已经没人认领）"
            );
        }
    }

    /// 有状态副本数的输入是**测出来的节点**，不是 values 里的一个数：chart 拿到
    /// `cluster.readyServers` 才算出 `min(HA, n)`。计数本身只有一份实现
    /// （`deploy/scripts/ready-servers.sh`，渲染链与这里都读它，解析由
    /// `deploy/scripts/tests/ready-servers.test.sh` 判）；这条断言钉引导器这一侧
    /// 确实是**调那个脚本**、并把结果送进 helm 渲染，而不是自己再解析一遍。
    #[test]
    fn stateful_replicas_come_from_the_measured_ready_servers() {
        let src = include_str!("main.rs");
        let probe = src
            .split("async fn probe_ready_servers(")
            .nth(1)
            .expect("probe_ready_servers 不在 main.rs 里");
        assert!(
            probe.contains("deploy/scripts/ready-servers.sh"),
            "引导器读的必须是渲染链那同一个脚本，不能自己再解析一遍节点"
        );
        let body = src
            .split("async fn deploy_via_helm(")
            .nth(1)
            .expect("deploy_via_helm 不在 main.rs 里");
        assert!(
            body.contains("cluster.readyServers") && body.contains("probe_ready_servers().await"),
            "helm 投递没有把实测的 ready server 数送进渲染"
        );
    }

    /// 进程级 harness：把单元落点与二进制落点指到临时目录，`systemctl` 用桩
    /// 记下每一次调用。判的是整段安装路径真的写下了单元、真的让 systemd 启用并
    /// 重启了它——不碰 /etc，也不需要 root。
    #[tokio::test]
    async fn installing_the_join_agent_writes_the_unit_and_starts_it() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = ENV_LOCK.lock().await;
        let root = std::env::temp_dir().join(format!("cogneva-a13-{}", std::process::id()));
        let bin_dir = root.join("bin");
        let sys_dir = root.join("systemd");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&sys_dir).unwrap();
        let log = root.join("systemctl.log");
        let stub = bin_dir.join("systemctl");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in \"is-active k3s\") exit 1 ;; esac\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let unit_path = sys_dir.join("cogneva-join-agent.service");
        let bin_path = root.join("cogneva-bootstrap");
        std::env::set_var("COGNEVA_JOIN_AGENT_UNIT_PATH", &unit_path);
        std::env::set_var("COGNEVA_BOOTSTRAP_BIN_PATH", &bin_path);
        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{}", bin_dir.display(), old_path));

        let result = install_join_agent_unit().await;

        std::env::set_var("PATH", old_path);
        std::env::remove_var("COGNEVA_JOIN_AGENT_UNIT_PATH");
        std::env::remove_var("COGNEVA_BOOTSTRAP_BIN_PATH");
        result.expect("install");

        let unit = std::fs::read_to_string(&unit_path).expect("unit written");
        assert!(unit.contains("Restart=on-failure"), "{unit}");
        assert!(
            unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap join"),
            "{unit}"
        );
        let calls = std::fs::read_to_string(&log).expect("systemctl stub log");
        for expected in [
            "daemon-reload",
            "enable cogneva-join-agent.service",
            "restart cogneva-join-agent.service",
        ] {
            assert!(
                calls.contains(expected),
                "systemctl {expected} missing: {calls}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The node-side unit is the join trigger itself: it must restart on
    /// failure (a CN mirror that is briefly unreachable is a retry, not a dead
    /// node), run the same `join` the manual path runs, and carry the mirror
    /// switch only when this host measured that it needs it.
    #[test]
    fn the_join_agent_unit_restarts_on_failure_and_carries_the_mirror_switch() {
        let unit = join_agent_unit(false);
        assert!(unit.contains("Restart=on-failure"), "{unit}");
        assert!(
            unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap join"),
            "{unit}"
        );
        assert!(unit.contains("WantedBy=multi-user.target"), "{unit}");
        assert!(
            !unit.contains("COGNEVA_CN_MIRROR"),
            "a host that did not measure the CN mirror must not be told to use it: {unit}"
        );
        let mirrored = join_agent_unit(true);
        assert!(
            mirrored.contains("Environment=\"COGNEVA_CN_MIRROR=1\""),
            "{mirrored}"
        );
    }

    /// `deploy/ha` 是迁移期的第二份拓扑源：NATS/Qdrant 的形状由 chart 的
    /// StatefulSet 渲染，bootstrap 不再 apply 一份静态清单。
    #[test]
    fn the_bootstrap_applies_no_static_ha_manifests() {
        let src = include_str!("main.rs");
        let body = src
            .split("async fn deploy_monitoring(")
            .nth(1)
            .expect("deploy_monitoring 不在 main.rs 里")
            .split("async fn deploy_manifests(")
            .next()
            .expect("deploy_monitoring 之后没有 deploy_manifests");
        assert!(
            !body.contains("deploy/ha"),
            "bootstrap 仍在 apply deploy/ha：那会让 NATS/Qdrant 有第二份形状"
        );
    }

    /// A machine whose overlay has peers but whose discovery probe has no
    /// reachable server is a candidate, not a blank site. Greenfielding it
    /// would start a second control plane on a machine that was meant to join
    /// one; the run must install the retrying join unit and stop instead.
    #[tokio::test]
    async fn a_candidate_with_peers_but_no_server_installs_the_join_unit() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = ENV_LOCK.lock().await;
        let root =
            std::env::temp_dir().join(format!("cogneva-a13-candidate-{}", std::process::id()));
        let bin_dir = root.join("bin");
        let sys_dir = root.join("systemd");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::create_dir_all(&sys_dir).unwrap();
        let log = root.join("systemctl.log");
        let systemctl = bin_dir.join("systemctl");
        std::fs::write(
            &systemctl,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in \"is-active k3s\") exit 1 ;; esac\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let unit_path = sys_dir.join("cogneva-join-agent.service");
        let bin_path = root.join("cogneva-bootstrap");
        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{}", bin_dir.display(), old_path));
        std::env::set_var("COGNEVA_JOIN_AGENT_UNIT_PATH", &unit_path);
        std::env::set_var("COGNEVA_BOOTSTRAP_BIN_PATH", &bin_path);

        let result = on_discovery_error(anyhow::anyhow!("no reachable server"), true).await;

        std::env::set_var("PATH", old_path);
        std::env::remove_var("COGNEVA_JOIN_AGENT_UNIT_PATH");
        std::env::remove_var("COGNEVA_BOOTSTRAP_BIN_PATH");
        assert!(
            result.expect("candidate decision"),
            "the run must stop before provisioning"
        );
        let unit = std::fs::read_to_string(&unit_path).expect("join unit written");
        assert!(unit.contains("Restart=on-failure"), "{unit}");
        assert!(
            unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap join"),
            "{unit}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The other side of the same rule: a host with no overlay peers is a
    /// genuinely blank first node and must still become the server. Without
    /// this assertion, a change that always treats a failed probe as a
    /// candidate would make a new site unable to bootstrap itself.
    #[tokio::test]
    async fn a_peerless_host_still_greenfields() {
        let result = on_discovery_error(anyhow::anyhow!("no peers"), false).await;
        assert!(
            !result.expect("greenfield decision"),
            "a peerless host must run the install path"
        );
    }

    /// A server must not add itself as an agent even if a stale join unit or an
    /// operator invokes `join` directly: the guard runs before discovery and
    /// before any config write.
    #[tokio::test]
    async fn join_refuses_to_run_on_a_server() {
        use std::os::unix::fs::PermissionsExt;
        let _guard = ENV_LOCK.lock().await;
        let root = std::env::temp_dir().join(format!("cogneva-a13-server-{}", std::process::id()));
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let systemctl = bin_dir.join("systemctl");
        std::fs::write(
            &systemctl,
            "#!/bin/sh\ncase \"$*\" in \"is-active k3s\") exit 0 ;; esac\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = root.join("config.yaml");
        let old_path = std::env::var("PATH").unwrap_or_default();
        let old_config = std::env::var("COGNEVA_K3S_CONFIG_PATH").ok();
        std::env::set_var("PATH", format!("{}:{}", bin_dir.display(), old_path));
        std::env::set_var("COGNEVA_K3S_CONFIG_PATH", &config);

        let result = join_cluster().await;

        std::env::set_var("PATH", old_path);
        match old_config {
            Some(v) => std::env::set_var("COGNEVA_K3S_CONFIG_PATH", v),
            None => std::env::remove_var("COGNEVA_K3S_CONFIG_PATH"),
        }
        assert!(result.is_ok(), "a server join is a no-op, not an error");
        assert!(
            !config.exists(),
            "the server guard must run before writing config"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod helm_delivery_single_writer_tests {
    use super::*;

    /// helm 投递的集群上不能同时跑 apply 部署器：部署器用 `kubectl apply` 写
    /// Deployment 的 image 与支撑 ConfigMap，helm 下一次升级走 server-side apply，
    /// 会在这些字段上与 `kubectl-client-side-apply` 冲突。断言钉在**公共入参**里，
    /// 因为 `template` 与 `upgrade` 共用同一份——只给 `upgrade` 加，清理依据的
    /// 清单就会与真正交付的清单不同。
    #[test]
    fn helm_delivery_turns_the_apply_deployer_off() {
        let args = helm_common_args(
            Path::new("/repo/deploy/helm/cogneva"),
            Path::new("/repo/deploy/helm/cogneva/profiles/k3s-single.yaml"),
            &[],
            "cogneva",
        );
        let sets: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "--set")
            .map(|w| w[1].as_str())
            .collect();
        assert!(
            sets.contains(&"mainlineDeployer.enabled=false"),
            "helm 投递必须关掉 apply 部署器，否则下一次 upgrade 会撞字段所有权；实得 {args:?}"
        );
        assert!(
            sets.contains(&"secrets.create=true"),
            "helm 投递仍要由 chart 生成安装期 Secret；实得 {args:?}"
        );
    }

    /// 升级必须带 `--force-conflicts`：另一个 field manager 持有容器 image 时，
    /// 不带它整次升级 409、release 停在 failed，而服务端 dry-run 仍然是绿的。
    /// 这条断言挂着的是"单写者边界要落到字段所有权上"，不只是关掉部署器。
    #[test]
    fn helm_upgrade_takes_the_fields_another_manager_still_owns() {
        let common = helm_common_args(
            Path::new("/repo/deploy/helm/cogneva"),
            Path::new("/repo/deploy/helm/cogneva/profiles/k3s-single.yaml"),
            &[],
            "cogneva",
        );
        let args = helm_upgrade_args(&common);
        assert_eq!(args[0], "upgrade");
        assert_eq!(args[1], "--install");
        assert!(
            args.iter().any(|a| a == "--force-conflicts"),
            "升级不带 --force-conflicts 时，另一个 manager 持有的字段会让整次升级失败；实得 {args:?}"
        );
        // 渲染给清理用的那一份不能带它：helm template 不认这个旗标，带上就渲染不出来，
        // 而渲染失败会静默跳过残留 env 清理与归属补标。
        assert!(
            !common.iter().any(|a| a == "--force-conflicts"),
            "公共入参同时喂给 helm template，那里不许出现 --force-conflicts"
        );
    }

    /// 换轨依据是「最新一版 deployed」，不是「release 对象存在」。这条夹具用的是
    /// 2026-10-19 那次失败留在现网上的真实输出：一条 failed 的 release 后面站着一台
    /// 由 apply 链正常滚动的集群；把它读成"归 helm 管"，下一次元启动就会把集群翻到
    /// helm 路径——chart 渲染 `:local` 浮动签，抹掉落地读数依赖的 `main-<rev>` tag，
    /// 并在 20+ 个对象的字段所有权上立刻失败。谁把这条改回"存在即 helm"，这里变红。
    /// principle: feedback_a_failed_release_does_not_authorize_helm_delivery
    #[test]
    fn a_failed_release_does_not_authorize_helm() {
        let live = br#"[{"name":"cogneva","namespace":"cogneva","revision":"2",
            "updated":"2026-10-19 18:06:13.536236263 +0800 CST","status":"failed",
            "chart":"cogneva-0.5.8","app_version":"0.5.8"}]"#;
        let status = release_status_from_list_json(live);
        assert_eq!(status.as_deref(), Some("failed"), "实得 {status:?}");
        assert!(
            !release_authorizes_helm(status.as_deref()),
            "failed 的 release 不能决定投递方式"
        );
        assert!(release_authorizes_helm(Some("deployed")));
        for not_a_winner in [
            None,
            Some("pending-install"),
            Some("pending-upgrade"),
            Some("uninstalling"),
        ] {
            assert!(
                !release_authorizes_helm(not_a_winner),
                "{not_a_winner:?} 不该被读成 helm 管着这台集群"
            );
        }
    }

    /// 没有同名 release 时解析必须交回 `None`，而不是拿到数组里第一条的 status：
    /// 同一命名空间里有别的 release 是常态，误取等于让别人的 release 替这台选路。
    #[test]
    fn another_release_status_is_not_this_clusters() {
        let other = br#"[{"name":"other","status":"deployed"}]"#;
        assert_eq!(release_status_from_list_json(other), None);
        assert_eq!(release_status_from_list_json(b"[]"), None);
        assert_eq!(release_status_from_list_json(b"not json"), None);
    }
}

// 产出面的边界（用例体与被 `#[cfg(test)]` 装点的项都去掉）只由这一份算法算。
// 自己按「第一处 `#[cfg(test)]` 之前」切，会在文件中间有一个 test-only 项时把
// 它之后的全部产出丢掉——「那里没有」与「那里没读」在判词上是同一句话。
//
// 挂在本文件顶层、而不是挂进下面的测试模块：`#[path]` 写在内联模块块里时按
// 「本文件的目录 ＋ 内联模块名」解析，而 `src/<模块名>/` 这条虚拟路径上的中间
// 目录并不存在，往上退几级就取不到文件。
#[cfg(test)]
#[path = "../../cogneva/tests/common/rust_production.rs"]
mod rust_production;

#[cfg(test)]
mod key_value_literal_tests {
    use super::rust_production::production_text;
    use cog_test_support::literal_values;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    /// 一个 `Key=value` 形状的字面量在这个 crate 的生产代码里只许写一遍。
    ///
    /// 这种字面量几乎都是「别人定的选项」：ssh 的 `-o` 选项、包管理器的环境开关。
    /// 写第二遍的那一刻，两处就是两份约定，而漂移不会报错——它会以某一处**少一个
    /// 选项**的形式发生。这里不是假设：ssh 选项曾经四处各写一遍，本机免密自检那一处
    /// 少了 `ConnectTimeout`，于是自检通过而装机连不上，两侧读起来都正常。
    fn collect_key_value_literals(dir: &Path, out: &mut BTreeMap<String, Vec<String>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                collect_key_value_literals(&path, out);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read source");
            // 测试夹具不在判据里：它们按定义是造场景，不是约定。边界由共享算法算。
            let text = production_text(&text);
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            for line in text.lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for value in quoted_key_values(line) {
                    out.entry(value).or_default().push(name.clone());
                }
            }
        }
    }

    /// 一行里所有 `"Key=value"` 形状的字面量。
    ///
    /// 引号、转义与行内第二处由 `cog_test_support::literal_values` 认；这里只判形状。
    /// 自己再扫一遍字节会多出第二份读法——旧抄件把 `\"` 当成字面量的结尾，与共享
    /// 读法对同一行给出的答案不同。
    fn quoted_key_values(line: &str) -> Vec<String> {
        literal_values(line)
            .into_iter()
            .filter(|value| {
                let key = value.split('=').next().unwrap_or("");
                value.contains('=')
                    && !value.contains(' ')
                    && !key.is_empty()
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
            })
            .map(str::to_string)
            .collect()
    }

    /// 对照：同一个字面量写两遍必须被报出来。少了这条，上面那条判据哪天读不到
    /// 任何字面量也照样是绿的。
    #[test]
    fn a_key_value_literal_written_twice_is_reported() {
        let dir = std::env::temp_dir().join(format!("bootstrap-kv-{}", std::process::id()));
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.rs"),
            "fn a() -> &'static str { \"BatchMode=yes\" }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("b.rs"),
            "fn b() -> &'static str { \"BatchMode=yes\" }\n",
        )
        .unwrap();
        let mut found = BTreeMap::new();
        collect_key_value_literals(&dir, &mut found);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        assert_eq!(
            found.get("BatchMode=yes").map(|files| files.len()),
            Some(2),
            "{found:?}"
        );
    }

    #[test]
    fn a_key_value_literal_is_written_once() {
        let mut found = BTreeMap::new();
        collect_key_value_literals(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.len() > 3,
            "只读到 {} 个 Key=value 字面量，这条判据没有题目",
            found.len()
        );
        let repeated: Vec<String> = found
            .iter()
            .filter(|(_, files)| files.len() > 1)
            .map(|(value, files)| format!("  {value:?}（{}）", files.join(", ")))
            .collect();
        assert!(
            repeated.is_empty(),
            "这些 Key=value 字面量写了不止一遍。第二处不会跟着第一处变，而漂移的\
             表现是某一处少一个选项，两侧都读作正常：\n{}",
            repeated.join("\n")
        );
    }
}

#[cfg(test)]
mod registry_port_tests {
    use super::*;

    /// 播种用的节点端口只有一条来源：清单刚建出来的那个 Service。
    ///
    /// 这条测试是因为 `30500` 曾经被抄进 `seed_cluster_registry`：副本写在今天是对的，
    /// chart 改了 `clusterRegistry.nodePort` 之后，播种推进旧端口、四部署 pin 新端口，
    /// 而播种自己报成功。所以读不到端口时必须是错误——不是回落到那个旧数。
    #[test]
    fn a_missing_node_port_is_an_error_not_a_default() {
        let what = "Service cogneva-registry 的 `registry` 端口的 nodePort";
        for reading in ["", "  ", "0", "abc"] {
            let err = parse_declared_port(reading, what)
                .expect_err(&format!("{reading:?} 不该判出一个端口"))
                .to_string();
            assert!(
                err.contains("nodePort"),
                "报错要点名读的是哪个字段，读到 {reading:?} 时是：{err}"
            );
        }
        assert_eq!(parse_declared_port("30500\n", what).unwrap(), 30500);
    }

    /// port-forward 的目标端口同样只有一条来源：`svc/cogneva` 上那个具名端口。
    ///
    /// 这里曾经写死 `:8080`（chart 的 `gateway.httpPort`）：values 挪了端口之后，
    /// port-forward 把宿主浏览器转到 Service 上没有的端口，而这条命令自己报「已建立」。
    #[test]
    fn the_port_forward_target_is_read_from_the_service_not_written_down() {
        let what = "Service cogneva 的 `http` 端口的 port";
        assert_eq!(parse_declared_port("8080", what).unwrap(), 8080);
        assert!(parse_declared_port("", what).is_err());
    }
}

/// 这棵树的根：一份算法，全仓共用。
///
/// `tests/` 之外，`src/` 里的单测也要问「这棵树在哪」。声明在这里而不是每个单测
/// 模块各写一条 `#[path]`：`#[path]` 的基准目录会随所在内联模块的嵌套层数变化，
/// 挪一次模块就得改一次路径；crate 根这一处的基准固定是 `src/`。
#[cfg(test)]
#[path = "../../cogneva/tests/common/root.rs"]
pub(crate) mod checkout;

#[cfg(test)]
mod measured_mirror_tests {
    use super::*;

    /// 实测优先：快的赢；只有一家答时那家赢；两家都不答才由 CN 标志兜底。
    #[test]
    fn the_measured_mirror_wins_and_cn_breaks_only_a_total_silence() {
        use std::time::Duration;
        let fast = Some(Duration::from_millis(100));
        let slow = Some(Duration::from_secs(2));
        assert_eq!(choose_git_mirror(fast, slow, false), GIT_MIRROR_GITEE);
        assert_eq!(choose_git_mirror(slow, fast, true), GIT_MIRROR_GITHUB);
        assert_eq!(choose_git_mirror(fast, None, false), GIT_MIRROR_GITEE);
        assert_eq!(choose_git_mirror(None, fast, true), GIT_MIRROR_GITHUB);
        assert_eq!(choose_git_mirror(None, None, true), GIT_MIRROR_GITEE);
        assert_eq!(choose_git_mirror(None, None, false), GIT_MIRROR_GITHUB);
    }
}

#[cfg(test)]
mod join_agent_unit_tests {
    use super::*;

    /// A peer is only a candidate until a node-side command runs. The trigger
    /// must survive a boot where the overlay is not up yet, and must not keep
    /// restarting after a successful join; otherwise the host either never
    /// joins or loops forever.
    #[test]
    fn the_join_trigger_retries_failures_but_not_a_successful_join() {
        let unit = join_agent_unit(false);
        assert!(unit.contains("After=network-online.target easytier.service"));
        assert!(unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap join"));
        assert!(unit.contains("COGNEVA_BOOTSTRAP_NONINTERACTIVE=1"));
        assert!(!unit.contains("COGNEVA_CN_MIRROR=1"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("RestartSec=30"));
        assert!(unit.contains("WantedBy=multi-user.target"));
    }

    /// The installer knows the site's network choice; the unit must carry it,
    /// otherwise every restart repeats the unreachable international asset
    /// download even though `join-agent-install` ran on a CN host.
    #[test]
    fn the_join_trigger_carries_the_installers_cn_mirror_choice() {
        let unit = join_agent_unit(true);
        assert!(unit.contains("Environment=\"COGNEVA_CN_MIRROR=1\""));
        assert!(unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap join"));
    }

    /// A host with no SELinux state must not be made to satisfy a package
    /// dependency it cannot enforce; an enforcing host must keep the policy.
    #[test]
    fn only_a_host_without_selinux_state_skips_the_policy_rpm() {
        assert_eq!(
            k3s_install_environment("K3S_URL=https://example:6443", true),
            "INSTALL_K3S_SKIP_SELINUX_RPM=true K3S_URL=https://example:6443"
        );
        assert_eq!(
            k3s_install_environment("K3S_URL=https://example:6443", false),
            "K3S_URL=https://example:6443"
        );
    }

    /// The join path runs the same installer as the server path. It must carry
    /// the SELinux skip on a host without policy state, and the CN mirror
    /// switch must stay outermost so the installer's URL selection sees it.
    #[test]
    fn join_install_environment_matches_the_server_path() {
        assert_eq!(
            k3s_join_install_environment(true, "K3S_URL=https://example:6443", true),
            "INSTALL_K3S_MIRROR=cn INSTALL_K3S_SKIP_SELINUX_RPM=true K3S_URL=https://example:6443"
        );
        assert_eq!(
            k3s_join_install_environment(false, "K3S_URL=https://example:6443", true),
            "INSTALL_K3S_SKIP_SELINUX_RPM=true K3S_URL=https://example:6443"
        );
        assert_eq!(
            k3s_join_install_environment(false, "K3S_URL=https://example:6443", false),
            "K3S_URL=https://example:6443"
        );
    }

    /// Installing the trigger writes one unit file and starts it; it must not
    /// fall through to asset unpacking and leave a work directory behind.
    #[test]
    fn join_agent_install_stops_before_asset_unpacking() {
        let main = include_str!("main.rs");
        let body = main
            .split("async fn main()")
            .nth(1)
            .expect("main 不在 main.rs 里");
        let install_at = body
            .find("install_join_agent_unit().await")
            .expect("main 没有分派 join-agent-install");
        let unpack_at = body
            .find("materialize_assets()")
            .expect("main 不再解包资产");
        assert!(
            install_at < unpack_at,
            "join-agent-install 的分派必须排在解包资产之前"
        );
    }
}
