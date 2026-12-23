// census-keep: shapes=clocks — 外部命令（apt-get、kubespray）的超时与重试都是这些工具自己的选项；删掉会让引导卡在它们的等待里，由工具约定兜住
//! kubespray 标准 Kubernetes 集群供给。
//!
//! 元启动新建集群时，除了默认的 K3s，还可以用 kubespray 官方容器镜像新建
//! 标准 Kubernetes（即 K8s）。本模块只负责"集群底座"：生成声明式 inventory /
//! group_vars、预检依赖、跑 kubespray 容器、接好 kubeconfig。cogneva 应用拓扑
//! 仍只来自 Helm chart——kubespray 产出的集群被 main.rs 的 `detect_profile()`
//! 识别为标准 K8s，走 `deploy/rendered/k8s-standard/`，本模块不碰应用清单。
//!
//! 决策默认值（零交互，可被 env 覆盖）：
//! - etcd：stacked（控制面节点同机，master 进 `[etcd]` 组），单 CP 的标准默认；
//! - CNI：Calico（`COGNEVA_K8S_CNI=flannel` 可换）；
//! - 容器运行时：containerd；
//! - 存储：local-path-provisioner 建默认 StorageClass；
//! - K8s 版本：跟 kubespray 钉的版本（保证 kubelet/apiserver/CRI 对齐）。
//!
//! 多控制面 HA（需稳定 LB endpoint）不在本次范围。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::process::Command;
use tracing::{info, warn};

use super::{cn_mirror, command_exists, docker_mirror_host, download, probe_alive, run};

/// kubespray 收尾后等节点注册的停顿：5s。
///
/// kubelet 报 Ready 与 apiserver 把它算进 node 列表之间有一个传播窗口；不等
/// 这一下，紧接着的 wait_all_nodes_ready 会先数到一个缺了节点的集群。
// cap: fixed — kubelet 报 Ready 与 apiserver 把它算进 node 列表之间有一个传播窗；不等这一下，紧接的 wait_all_nodes_ready 会先数到一个缺了节点的集群
// keep: 删掉后会在 apiserver 还没把节点算进列表时就开始等就绪，把缺节点的集群判成坏；由「Ready 到 node list 的传播窗」兜住
const NODE_REGISTRATION_SETTLE: Duration = Duration::from_secs(5);

/// kubespray 容器镜像 tag（跟随官方稳定版，它钉住经测试的 K8s 版本矩阵）。
pub(crate) const KUBESPRAY_TAG: &str = "v2.31.0";

/// 工作目录：inventory 与 group_vars 落这里，挂载进 kubespray 容器。
fn work_dir() -> PathBuf {
    cog_core::paths::data_path("kubespray")
}

/// 解析后的节点 SSH 目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeSpec {
    /// inventory 里的主机名（ansible inventory alias）。
    name: String,
    host: String,
    user: String,
    port: Option<u16>,
}

/// 解析 "user@ip[:port]" / "ip[:port]" / "ip" 为节点规格（纯函数，便于单测）。
pub(crate) fn parse_node(name: impl Into<String>, target: &str) -> NodeSpec {
    let name = name.into();
    let (user_part, host_part) = match target.split_once('@') {
        Some((u, h)) => (u.to_string(), h.to_string()),
        None => ("root".to_string(), target.to_string()),
    };
    let (host, port) = match host_part.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h.to_string(), p.parse::<u16>().ok())
        }
        _ => (host_part, None),
    };
    NodeSpec {
        name,
        host,
        user: user_part,
        port,
    }
}

/// The nodes a kubespray run is given, as (inventory alias, SSH target).
///
/// One source for the inventory and for the per-node `host_vars` files: a
/// node's share is derived from its own readings, so an alias that disagreed
/// between the two would put one machine's numbers on another.
fn inventory_nodes(workers: &[String]) -> Vec<(String, String)> {
    std::iter::once(("master-0".to_string(), "127.0.0.1".to_string()))
        .chain(
            workers
                .iter()
                .enumerate()
                .map(|(i, t)| (format!("worker-{i}"), t.clone())),
        )
        .collect()
}

/// 渲染 kubespray inventory。
///
/// 本机（master-0）始终是唯一 control-plane + stacked etcd；`workers` 里声明的
/// 节点作 kube_node。单节点（无 worker）时 master-0 同时进 kube_node 组
/// （all-in-one）。所有节点经 SSH 连接：master 走 127.0.0.1（容器 `--network=host`
/// 后即宿主），worker 走各自 IP；因此预检要保证 root 密钥对本机与各节点免密可达。
pub(crate) fn render_inventory(workers: &[String]) -> String {
    let mut out = String::new();
    out.push_str("[all]\n");
    let specs: Vec<NodeSpec> = inventory_nodes(workers)
        .into_iter()
        .map(|(name, target)| parse_node(name, &target))
        .collect();
    for s in &specs {
        let mut line = format!("{} ansible_host={} ansible_user={}", s.name, s.host, s.user);
        if let Some(p) = s.port {
            line.push_str(&format!(" ansible_port={p}"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("\n[kube_control_plane]\nmaster-0\n");
    out.push_str("\n[etcd]\nmaster-0\n");
    out.push_str("\n[kube_node]\n");
    // master-0 始终是 specs 的第一项：没有 worker 时它是唯一的 kube_node
    // （all-in-one，控制面同时承载工作负载），有 worker 时它只作控制面。
    if workers.is_empty() {
        out.push_str("master-0\n");
    }
    for s in specs.iter().skip(1) {
        out.push_str(&s.name);
        out.push('\n');
    }
    out.push_str("\n[k8s_cluster:children]\nkube_control_plane\nkube_node\n");
    out
}

/// 各 registry 的镜像前缀（kubespray 按 registry 分别取镜像仓库地址）。
pub(crate) struct ImageRepoProxies {
    pub docker: String,
    pub quay: String,
    pub kube: String,
    pub gcr: String,
    pub github: String,
}

/// 由**已选定**的 docker 镜像站推出各 registry 的代理前缀。
///
/// 只有 daocloud 提供按 registry 分域的代理（k8s-gcr / gcr / quay / ghcr 各一个
/// 子域）；其余镜像站只代理 docker.io，所以它们的其余前缀整体回落到该站的 docker
/// 前缀——命不命中取决于该站是否真收录了这些仓库，拉不到就是拉不到。这比反过来
/// 把这些仓库写死在 daocloud 上诚实：写死会让上面的换站逻辑形同虚设（换了一个
/// 只代理 docker.io 的站，系统镜像却还指向 daocloud）。
pub(crate) fn proxies_from_map(map: &str, docker_host: &str) -> ImageRepoProxies {
    let mut proxies = ImageRepoProxies {
        docker: docker_host.to_string(),
        quay: docker_host.to_string(),
        kube: docker_host.to_string(),
        gcr: docker_host.to_string(),
        github: docker_host.to_string(),
    };
    for line in map.lines() {
        let Some((registry, host)) = line.split_once(' ') else {
            continue;
        };
        let host = host.trim();
        if host.is_empty() {
            continue;
        }
        match registry {
            "docker" => proxies.docker = host.to_string(),
            "quay" => proxies.quay = host.to_string(),
            "kube" => proxies.kube = host.to_string(),
            "gcr" => proxies.gcr = host.to_string(),
            "github" => proxies.github = host.to_string(),
            _ => {}
        }
    }
    proxies
}

/// 各 registry 代理前缀由元启动 bootstrap.sh 的
/// meta_bootstrap_image_proxy_hosts 给出，不在 Rust 侧另写镜像站子域表。
pub(crate) async fn proxies_for(docker_host: &str) -> ImageRepoProxies {
    let map = super::bootstrap_sh_args("meta_bootstrap_image_proxy_hosts", &[docker_host])
        .await
        .unwrap_or_default();
    proxies_from_map(&map, docker_host)
}

/// 渲染 group_vars/k8s_cluster/cogneva.yml。
///
/// 基础项给零决策默认值（containerd / CNI / local-path 默认 SC）；CN 受限网络
/// 追加镜像仓库覆写与 containerd registry mirror，让系统镜像不走直连。
pub(crate) fn render_group_vars(cn: bool, cni: &str, proxies: &ImageRepoProxies) -> String {
    let mut y = String::new();
    y.push_str("---\n");
    y.push_str("# 由 cogneva 元启动生成：标准 K8s 集群供给（kubespray）。\n");
    y.push_str("container_manager: containerd\n");
    y.push_str(&format!("kube_network_plugin: {cni}\n"));
    y.push_str("local_path_provisioner_enabled: true\n");
    if cn {
        y.push_str("\n# CN 受限网络：系统镜像走探活选定的镜像站。\n");
        y.push_str(&format!("kube_image_repo: {}\n", proxies.kube));
        y.push_str(&format!("gcr_image_repo: {}\n", proxies.gcr));
        y.push_str(&format!("docker_image_repo: {}\n", proxies.docker));
        y.push_str(&format!("quay_image_repo: {}\n", proxies.quay));
        y.push_str(&format!("github_image_repo: {}\n", proxies.github));
        // local-path helper 镜像默认写死 docker.io/library/busybox，需显式改。
        y.push_str(&format!(
            "local_path_provisioner_helper_image_repo: {}/library/busybox\n",
            proxies.docker
        ));
        y.push_str("containerd_registries_mirrors:\n");
        for (prefix, host) in [
            ("docker.io", &proxies.docker),
            ("registry.k8s.io", &proxies.kube),
            ("quay.io", &proxies.quay),
        ] {
            y.push_str(&format!(
                "  - prefix: {prefix}\n    mirrors:\n      - host: https://{host}\n        capabilities: [\"pull\", \"resolve\"]\n"
            ));
        }
    }
    y
}

/// 选定 kubespray 容器镜像引用。
///
/// 默认 `quay.io/kubespray/kubespray:<tag>`；CN 模式用探活选定的 quay 代理前缀
/// （与 render_group_vars 同源，不另写一份候选）。`COGNEVA_KUBESPRAY_IMAGE` 可整体覆盖。
pub(crate) async fn kubespray_image(cn: bool, proxies: &ImageRepoProxies) -> String {
    if let Ok(img) = std::env::var("COGNEVA_KUBESPRAY_IMAGE") {
        if !img.trim().is_empty() {
            return img.trim().to_string();
        }
    }
    let default = format!("quay.io/kubespray/kubespray:{KUBESPRAY_TAG}");
    if !cn {
        return default;
    }
    let mirrored = format!("{}/kubespray/kubespray:{KUBESPRAY_TAG}", proxies.quay);
    let probe = format!("https://{}/v2/", proxies.quay);
    if probe_alive(&probe, download::PROBE).await {
        return mirrored;
    }
    warn!("kubespray 镜像站不可达: {probe}，回退默认 {default}（拉取可能失败）");
    default
}

/// 确保本机有能"运行容器"的运行时（buildah 只能 build 不能 run）。
/// 返回命令名（podman 或 docker）。
pub(crate) async fn ensure_container_runner() -> Result<String> {
    // Prefer the containerd-native runner when present; podman is the
    // installed fallback. Docker is deliberately not selected.
    if command_exists("nerdctl").await {
        return Ok("nerdctl".into());
    }
    if command_exists("podman").await {
        return Ok("podman".into());
    }
    info!("安装 podman（用于运行 kubespray 容器；目标节点运行时仍是 containerd，不选 docker）...");
    sh_on(None, &package_install_command("podman")).await?;
    Ok("podman".into())
}

/// 每一处 ssh 调用共用的选项，只在这里写一次。
///
/// 四处各写过一遍，而且已经漂过一次：本机免密自检那一处少了 `ConnectTimeout`，
/// 于是「自检通过」和「装机能连上」判的不是同一件事——自检会在一个装机会放弃的
/// 目标上一直等着。非交互（BatchMode）、连接有界、接受尚未见过的 host key：这三条
/// 是同一次零操作安装的三个前提，分开写就会分开变。
pub(crate) const SSH_OPTIONS: [&str; 3] = [
    "BatchMode=yes",
    "ConnectTimeout=10",
    "StrictHostKeyChecking=accept-new",
];

/// [`SSH_OPTIONS`] 展开成 `-o <option>` 的实参序列，接在 `ssh` 后面。
pub(crate) fn base_ssh_args() -> Vec<String> {
    SSH_OPTIONS
        .iter()
        .flat_map(|option| ["-o".to_string(), (*option).to_string()])
        .collect()
}

/// The SSH invocation every remote call in this module shares: non-interactive
/// (BatchMode, so a missing key fails instead of prompting), bounded by a
/// connect timeout, and told to accept a host key it has not seen -- these are
/// nodes the caller just declared, and a prompt here would hang a zero-touch
/// install.
fn ssh_args(target: &str, remote_cmd: &str) -> Vec<String> {
    let spec = parse_node("target", target);
    let mut args = base_ssh_args();
    if let Some(p) = spec.port {
        args.push("-p".into());
        args.push(p.to_string());
    }
    args.push(format!("{}@{}", spec.user, spec.host));
    args.push(remote_cmd.to_string());
    args
}

/// 在目标上执行一条 shell 命令（本机 local，远端经 SSH 免密）。
async fn sh_on(target: Option<&str>, remote_cmd: &str) -> Result<()> {
    match target {
        None => {
            let status = Command::new("sh")
                .args(["-c", remote_cmd])
                .stdin(Stdio::null())
                .status()
                .await?;
            if !status.success() {
                bail!("本机命令失败: {remote_cmd}");
            }
            Ok(())
        }
        Some(node) => {
            let args = ssh_args(node, remote_cmd);
            let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            run("ssh", &arg_refs)
                .await
                .with_context(|| format!("远端命令失败 {node}（需本机到目标 SSH 免密可达）"))?;
            Ok(())
        }
    }
}

/// 在目标上执行一条命令并取回它的标准输出。
///
/// 与 `sh_on` 同一套 SSH 选项：能跑通预检的节点，这里也应当可达。失败一律
/// 归入 `None`——调用方要的是"读到 / 没读到"这个二值，读不到时该告警点名该
/// 节点，而不是替它猜一个数。
async fn sh_on_capture(target: &str, remote_cmd: &str) -> Option<String> {
    let args = ssh_args(target, remote_cmd);
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = Command::new("ssh")
        .args(&arg_refs)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Install one package using whichever package manager the target has.
/// Dependencies are not preconditions: the provisioning path installs them.
pub(crate) fn package_install_command(package: &str) -> String {
    // 远端节点的 apt 源不归我们改（那是别人机器上的配置）。这里不用 `timeout`
    // 包住整条 apt：到点就杀会杀了正在落盘的 dpkg，留下一个坏掉的包数据库，而
    // 安装本身可能只差最后几个包。改用 apt 自己的连接级界——一次连接多久没有
    // 数据就放弃（Acquire::*::Timeout）、等别的 apt 放锁最多多久（DPkg::Lock）。
    // 这两个数都只判「这一条连接/这把锁停住了」，不判「整个安装跑了多久」。
    let apt = "apt-get -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30 \
               -o Acquire::Retries=2 -o DPkg::Lock::Timeout=300";
    format!(
        "if command -v apt-get >/dev/null 2>&1; then ({apt} update && {apt} install -y {package}); \
         elif command -v dnf >/dev/null 2>&1; then dnf install -y {package}; \
         elif command -v yum >/dev/null 2>&1; then yum install -y {package}; \
         elif command -v apk >/dev/null 2>&1; then apk add {package}; \
         else echo 'no package manager to install {package}' >&2; exit 1; fi"
    )
}

/// 预检：python3（kubespray 目标节点依赖）+ 本机 SSH 自可达（all-in-one ansible
/// 经 127.0.0.1 连本机）。target 为 None 表示本机。
async fn ensure_python(target: Option<&str>) -> Result<()> {
    let ensure = format!(
        "python3 --version >/dev/null 2>&1 || ({})",
        package_install_command("python3")
    );
    sh_on(target, &ensure).await
}

/// 保证 root 能以密钥免密 SSH 到本机 127.0.0.1（kubespray 容器经 host 网络连本机）。
async fn ensure_localhost_ssh() -> Result<()> {
    // 确保 sshd 在跑。
    let sshd_install = format!(
        "command -v sshd >/dev/null 2>&1 || ({})",
        package_install_command("openssh-server")
    );
    sh_on(None, &sshd_install).await?;
    sh_on(
        None,
        "(systemctl start ssh 2>/dev/null || service ssh start 2>/dev/null || true)",
    )
    .await?;
    // 确保有 root 密钥并授权本机。
    sh_on(
        None,
        "test -f /root/.ssh/id_rsa || ssh-keygen -t rsa -N '' -f /root/.ssh/id_rsa",
    )
    .await?;
    sh_on(
        None,
        "mkdir -p /root/.ssh && grep -qf /root/.ssh/id_rsa.pub /root/.ssh/authorized_keys 2>/dev/null || cat /root/.ssh/id_rsa.pub >> /root/.ssh/authorized_keys; chmod 600 /root/.ssh/authorized_keys",
    )
    .await?;
    // 验证免密自连。
    // 自检用**同一批选项**：自检与装机判的是同一件事，两套选项时自检会在一台
    // 装机其实连不上的机器上通过（这里原来就少一条 ConnectTimeout）。
    let mut self_check_args = base_ssh_args();
    self_check_args.push("root@127.0.0.1".into());
    self_check_args.push("true".into());
    let ok = Command::new("ssh")
        .args(&self_check_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        bail!("root 无法免密 SSH 到本机 127.0.0.1；kubespray all-in-one/单机控制面需要本机 sshd 允许 root 密钥登录");
    }
    Ok(())
}

async fn ssh_succeeds(target: &str, remote_cmd: &str) -> bool {
    let args = ssh_args(target, remote_cmd);
    Command::new("ssh")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Standard K8s node minimum as kubespray documents it (memory and CPU floors).
/// Hardware cannot be installed, so this is a real decision input rather than
/// a software-dependency precondition.
pub(crate) fn hardware_meets_k8s_requirements(mem_total_mb: u64, cpu_cores: u32) -> bool {
    mem_total_mb >= 2048 && cpu_cores >= 2
}

fn prep_url(target: &str, path: &str) -> String {
    let spec = parse_node("target", target);
    let host = if spec.host.contains(':') {
        format!("[{}]", spec.host)
    } else {
        spec.host
    };
    format!("http://{host}:{}{path}", crate::prep::PREP_PORT)
}

/// Non-mutating hardware/access gate for choosing standard K8s automatically.
///
/// Each discovered candidate runs the worker prep service. This reads its
/// measured hardware and blank flag over HTTP; no SSH service is required at
/// decision time. SSH, python3, containerd/nerdctl/podman and the kubespray
/// image are installed or downloaded by provisioning after the decision.
pub(crate) async fn preflight(workers: &[String]) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(cogneva_bootstrap::admitter::CONNECTION_TIMEOUT)
        .build()
        .context("build prep client")?;
    for worker in workers {
        let url = prep_url(worker, "/prep/status");
        let response = client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("读取工作节点 {worker} prep 状态失败（{url}）"))?;
        if !response.status().is_success() {
            bail!("工作节点 {worker} prep 状态返回 {}", response.status());
        }
        let status: serde_json::Value = response
            .json()
            .await
            .with_context(|| format!("解析工作节点 {worker} prep 状态失败"))?;
        if status.get("blank").and_then(|v| v.as_bool()) != Some(true) {
            bail!("工作节点 {worker} 已经运行 Kubernetes/K3s，不是空白供给目标");
        }
        let mem = status
            .get("mem_total_mb")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cpu = status
            .get("cpu_cores")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        if !hardware_meets_k8s_requirements(mem, cpu) {
            bail!("工作节点 {worker} 硬件资源不满足标准 K8s 要求（{mem}MiB / {cpu} 核）");
        }
    }
    Ok(())
}

/// Install SSH/python3 on each discovered worker through its prep service,
/// authorize this control node's public key, and wait until passwordless SSH
/// actually works. This runs only after the hardware gate chose standard K8s.
pub(crate) async fn prepare_workers(workers: &[String]) -> Result<()> {
    ensure_localhost_ssh().await?;
    let pubkey = std::fs::read_to_string("/root/.ssh/id_rsa.pub")
        .context("读取控制机 SSH 公钥 /root/.ssh/id_rsa.pub 失败")?;
    let pubkey = pubkey.trim().to_string();
    if pubkey.is_empty() {
        bail!("控制机 SSH 公钥为空");
    }
    // Package installs may take as long as the package manager needs; no
    // wall clock cuts them off.
    let client = reqwest::Client::builder()
        .build()
        .context("build prep client")?;
    for worker in workers {
        let url = prep_url(worker, "/prep/prepare");
        let response = client
            .post(&url)
            .json(&serde_json::json!({"ssh_public_key": pubkey}))
            .send()
            .await
            .with_context(|| format!("调用工作节点 {worker} prep 失败（{url}）"))?;
        if !response.status().is_success() {
            let body = match response.text().await {
                Ok(body) => body,
                Err(error) => format!("<响应体读取失败: {error}>"),
            };
            bail!("工作节点 {worker} prep 失败：{body}");
        }
        let mut ready = false;
        for _ in 0..30 {
            if ssh_succeeds(worker, "true").await {
                ready = true;
                break;
            }
            // wall: 等=worker prep 启动 sshd 后首次免密 SSH 应答 / 等不到=最多 30 拍后报错 / 续跑=调用方下一轮重新尝试
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if !ready {
            bail!("工作节点 {worker} prep 后仍无法免密 SSH 登录");
        }
    }
    Ok(())
}

/// 拉取 kubespray 镜像。
async fn pull_image(runner: &str, image: &str) -> Result<()> {
    info!("拉取 kubespray 镜像: {image}");
    run(runner, &["pull", image]).await?;
    Ok(())
}

/// 跑完 kubespray 后把 kubeconfig 接到 root 默认位置（标准 K8s 不写 K3s 的
/// KUBECONFIG），保证后续 kubectl 可用。
async fn wire_kubeconfig() -> Result<()> {
    let admin = Path::new(crate::prep::KUBERNETES_ADMIN_CONF);
    if !admin.exists() {
        bail!("kubespray 跑完但 /etc/kubernetes/admin.conf 不存在");
    }
    sh_on(
        None,
        "mkdir -p /root/.kube && cp /etc/kubernetes/admin.conf /root/.kube/config",
    )
    .await?;
    Ok(())
}

/// A node's own memory and CPU count, read over SSH.
///
/// The same two readings the K3s path takes from an agent before it first
/// starts, taken here for every node in the inventory: a node's share must
/// come from its own machine, not from the control plane's.
async fn read_node_readings(target: &str) -> Option<cogneva_bootstrap::NodeReadings> {
    // MemTotal is in kB; nproc is the CPU count the kubelet will see.
    let out = sh_on_capture(target, &cogneva_bootstrap::node_capacity_probe()).await?;
    cogneva_bootstrap::parse_node_readings(&out)
}

/// Write each node's QoS account where kubespray will read it.
///
/// `host_vars/<alias>.yml` sits beside the inventory file the container
/// mounts, so ansible resolves it per node. A node whose readings did not come
/// back gets no file and a warning naming it: kubespray would then fall back to
/// its own fixed reservation for that node, which is a smaller share than this
/// node's table asks for, and silence would hide that.
async fn write_node_host_vars(work: &Path, workers: &[String]) -> Result<()> {
    let dir = work.join("host_vars");
    tokio::fs::create_dir_all(&dir)
        .await
        .context("创建 host_vars 目录")?;
    for (name, target) in inventory_nodes(workers) {
        let Some(readings) = read_node_readings(&target).await else {
            warn!(
                "读不到 {name}（{target}）的内存 / 核数：该节点不会被写入 host_vars，\
                 kubespray 会按它自己的固定值（100m/256Mi + 500m/512Mi）预留，\
                 对大盘节点偏小"
            );
            continue;
        };
        let qos = cogneva_bootstrap::node_qos(readings.mem_total_mb, readings.cpu_cores);
        // 镜像库的年龄上限不依赖读数，但 kubespray 的 kubelet 配置是按节点渲染的，
        // 所以它跟 QoS 一起写进同一份 host_vars——同一个文件的同一个文档。
        tokio::fs::write(
            dir.join(format!("{name}.yml")),
            format!(
                "{}{}",
                cogneva_bootstrap::kubespray_qos_host_vars(&qos),
                cogneva_bootstrap::kubespray_image_gc_vars()
            ),
        )
        .await
        .with_context(|| format!("写 host_vars/{name}.yml"))?;
        info!(
            "节点 QoS（{name}: {}MiB / {} 核）：非 Pod 预留 cpu={}m / memory={}MiB，\
             memory.available<{}MiB 触发驱逐",
            readings.mem_total_mb,
            readings.cpu_cores,
            qos.reserved_cpu_milli,
            qos.reserved_memory_mb,
            qos.eviction_memory_mb
        );
    }
    Ok(())
}

/// 供给标准 Kubernetes 集群：预检 → 渲染 inventory/group_vars → 跑 kubespray 容器
/// → 接 kubeconfig。`workers` 是调用方给的候选工作节点列表；元启动不再从环境
/// 读一份人工清单，因此总是传空切片（单控制面），其余节点自发现加入。
pub(crate) async fn run_kubespray(workers: &[String]) -> Result<()> {
    let cn = cn_mirror();
    let cni = std::env::var("COGNEVA_K8S_CNI").unwrap_or_else(|_| "calico".into());
    // apt 源在这一步换：下面的 podman / python3 / openssh-server 都走 apt，
    // 只换一处就够（幂等标记防止重复改）。
    crate::apt::ensure_cn_apt_mirror(cn).await?;
    let runner = ensure_container_runner().await?;

    info!(
        "kubespray 预检：本机与 {0} 个工作节点的 python3 / SSH ...",
        workers.len()
    );
    ensure_python(None).await?;
    ensure_localhost_ssh().await?;
    for w in workers {
        ensure_python(Some(w)).await?;
    }

    // 镜像站只探一次：kubespray 容器镜像与 group_vars 里的系统镜像前缀都从这一份
    // 选定结果推出来，两处不会各选各的（过去 group_vars 写死 daocloud，
    // kubespray 容器却按探活换站，换站时两边指的是不同镜像站）。
    let proxies = proxies_for(docker_mirror_host().await).await;
    let image = kubespray_image(cn, &proxies).await;
    pull_image(&runner, &image).await?;

    let work = work_dir();
    tokio::fs::create_dir_all(work.join("group_vars/k8s_cluster"))
        .await
        .context("创建 kubespray 工作目录")?;
    tokio::fs::write(work.join("inventory.ini"), render_inventory(workers))
        .await
        .context("写 inventory.ini")?;
    tokio::fs::write(
        work.join("group_vars/k8s_cluster/cogneva.yml"),
        render_group_vars(cn, &cni, &proxies),
    )
    .await
    .context("写 group_vars")?;
    // Before the container runs: these files are the input of the run, and a
    // node provisioned without them keeps kubespray's fixed reservation until
    // someone re-runs the playbook.
    write_node_host_vars(&work, workers).await?;

    info!("运行 kubespray {KUBESPRAY_TAG}（CNI={cni}, CN={cn}）部署标准 Kubernetes ...");
    let work_str = work.to_string_lossy().to_string();
    let args: Vec<String> = vec![
        "run".into(),
        "--rm".into(),
        "--network=host".into(),
        "-v".into(),
        format!("{work_str}:/inventory:ro"),
        "-v".into(),
        "/root/.ssh:/root/.ssh:ro".into(),
        image,
        "ansible-playbook".into(),
        "-i".into(),
        "/inventory/inventory.ini".into(),
        "cluster.yml".into(),
        "-b".into(),
    ];
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if let Err(e) = run(&runner, &arg_refs).await {
        bail!(
            "kubespray 部署失败：{e:#}。inventory/group_vars 在 {work_str}/，\
             可据此重跑 ansible-playbook 排障"
        );
    }

    wire_kubeconfig().await?;
    info!("标准 Kubernetes 集群就绪（kubespray），kubeconfig 已接 /root/.kube/config");
    // 给节点一点时间注册，main.rs 随后会 wait_all_nodes_ready。
    tokio::time::sleep(NODE_REGISTRATION_SETTLE).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k8s_node_requirement_is_two_cores_and_two_gib() {
        assert!(hardware_meets_k8s_requirements(2048, 2));
        assert!(!hardware_meets_k8s_requirements(2047, 2));
        assert!(!hardware_meets_k8s_requirements(2048, 1));
        assert!(hardware_meets_k8s_requirements(8192, 4));
    }

    #[test]
    fn parse_node_variants() {
        let a = parse_node("n", "root@10.0.0.7:2222");
        assert_eq!(
            a,
            NodeSpec {
                name: "n".into(),
                host: "10.0.0.7".into(),
                user: "root".into(),
                port: Some(2222),
            }
        );
        let b = parse_node("n", "ubuntu@10.0.0.8");
        assert_eq!(b.user, "ubuntu");
        assert_eq!(b.host, "10.0.0.8");
        assert_eq!(b.port, None);
        let c = parse_node("n", "10.0.0.9");
        assert_eq!(c.user, "root");
        assert_eq!(c.host, "10.0.0.9");
    }

    #[test]
    fn single_node_inventory_is_all_in_one() {
        let inv = render_inventory(&[]);
        assert!(inv.contains("master-0 ansible_host=127.0.0.1 ansible_user=root"));
        assert!(inv.contains("[kube_control_plane]\nmaster-0"));
        assert!(inv.contains("[etcd]\nmaster-0"));
        // 单节点：master 同时是 worker。
        assert!(inv.contains("[kube_node]\nmaster-0"));
        // 没有 worker 别名。
        assert!(!inv.contains("worker-0"));
    }

    #[test]
    fn multi_node_inventory_roles() {
        let inv = render_inventory(&["root@10.0.0.7:2200".into(), "ubuntu@10.0.0.8".into()]);
        assert!(inv.contains("worker-0 ansible_host=10.0.0.7 ansible_user=root ansible_port=2200"));
        assert!(inv.contains("worker-1 ansible_host=10.0.0.8 ansible_user=ubuntu"));
        assert!(inv.contains("[kube_node]\nworker-0\nworker-1"));
        // 多节点：master 不进 kube_node。
        let node_group = inv.split("[kube_node]").nth(1).unwrap();
        assert!(!node_group.contains("master-0"));
        assert!(inv.contains("[k8s_cluster:children]"));
    }

    #[test]
    fn group_vars_defaults() {
        let y = render_group_vars(false, "calico", &proxies_from_map("docker docker.m.daocloud.io\nquay quay.m.daocloud.io\nkube k8s-gcr.m.daocloud.io\ngcr gcr.m.daocloud.io\ngithub ghcr.m.daocloud.io", "docker.m.daocloud.io"));
        assert!(y.contains("container_manager: containerd"));
        assert!(y.contains("kube_network_plugin: calico"));
        assert!(y.contains("local_path_provisioner_enabled: true"));
        // 非 CN 不带镜像覆写。
        assert!(!y.contains("m.daocloud.io"));
        assert!(!y.contains("containerd_registries_mirrors"));
    }

    #[test]
    fn group_vars_cn_has_mirrors_and_flannel_override() {
        let y = render_group_vars(true, "flannel", &proxies_from_map("docker docker.m.daocloud.io\nquay quay.m.daocloud.io\nkube k8s-gcr.m.daocloud.io\ngcr gcr.m.daocloud.io\ngithub ghcr.m.daocloud.io", "docker.m.daocloud.io"));
        assert!(y.contains("kube_network_plugin: flannel"));
        assert!(y.contains("kube_image_repo: k8s-gcr.m.daocloud.io"));
        assert!(y.contains("docker_image_repo: docker.m.daocloud.io"));
        assert!(y.contains(
            "local_path_provisioner_helper_image_repo: docker.m.daocloud.io/library/busybox"
        ));
        assert!(y.contains("containerd_registries_mirrors"));
        assert!(y.contains("prefix: registry.k8s.io"));
        assert!(y.contains("prefix: quay.io"));
    }

    /// 换站之后 group_vars 必须跟着换。过去的形态是：镜像站按探活选，而这里
    /// 写死 daocloud —— 选中的站和系统镜像实际拉的站不是同一个，两台"镜像站"
    /// 都失效时也看不出来。
    #[test]
    fn group_vars_follow_the_selected_mirror_host() {
        let y = render_group_vars(true, "calico", &proxies_from_map("docker docker.1ms.run\nquay docker.1ms.run\nkube docker.1ms.run\ngcr docker.1ms.run\ngithub docker.1ms.run", "docker.1ms.run"));
        assert!(y.contains("docker_image_repo: docker.1ms.run"));
        assert!(
            y.contains("local_path_provisioner_helper_image_repo: docker.1ms.run/library/busybox")
        );
        assert!(y.contains("- host: https://docker.1ms.run"));
        assert!(!y.contains("m.daocloud.io"), "换站后仍指向 daocloud");
    }

    /// `host_vars` 的文件名就是 inventory 里的别名，ansible 按别名找这两份文件：
    /// 名字对不上时那份配置被静默忽略，节点照常起来、只是没有预留，没有任何
    /// 一步会说这件事。
    #[test]
    fn host_var_names_match_the_inventory_aliases() {
        let workers = vec![
            "root@10.0.0.7:2200".to_string(),
            "ubuntu@10.0.0.8".to_string(),
        ];
        let nodes = inventory_nodes(&workers);
        assert_eq!(
            nodes.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            vec!["master-0", "worker-0", "worker-1"]
        );
        let inv = render_inventory(&workers);
        for (name, target) in &nodes {
            let spec = parse_node(name, target);
            assert!(
                inv.contains(&format!("{name} ansible_host={} ", spec.host)),
                "{name} 的别名 / 地址在 inventory 里对不上"
            );
        }
        // 读回用的目标与 ansible 连的是同一个地址：master-0 走回环（容器
        // --network=host 后即宿主），worker 走各自声明的地址。
        assert_eq!(nodes[0].1, "127.0.0.1");
        assert_eq!(nodes[1].1, "root@10.0.0.7:2200");
    }

    #[test]
    fn default_image_ref_uses_quay() {
        // 非 CN：直接拼默认引用（不走 async 探活）。
        assert_eq!(
            format!("quay.io/kubespray/kubespray:{KUBESPRAY_TAG}"),
            "quay.io/kubespray/kubespray:v2.31.0"
        );
    }
}
