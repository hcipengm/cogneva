//! 接纳面：把「可信网络里的新 peer」变成「已入群的 node」。
//!
//! 零参数发现只回答 server 在哪；凭证要有人发。这个进程就是发凭证的那一端：
//!
//! - **候选** ＝ 可信网络里的 peer − 已经是 node 的那些。两者都从现场读，
//!   没有人工清单：peer 来自 easytier 的 peer 列表（由运维面写成一行一个），
//!   node 来自 apiserver 的 node 对象。
//! - **身份**用地址绑定：请求的来源地址必须在该 peer 的地址集合里。peer id
//!   与 hostname 只是给人看的标签，地址才是网络层能验的东西。
//! - **一次性是事件形状的**：同一个 peer 在成为 node 之前可以重试（安装可能
//!   中途失败），一旦它以 node 出现，候选集合里就没有它了，凭证随即不再发放。
//!   不靠一个拍出来的过期时间——过期的判据是「已经入群」，不是钟。
//! - **LAN 应答**：同一个进程监听发现协议的端口，回答 server 地址，站内新节点
//!   因此不必先解析魔法 DNS。
//! - **密钥年龄是信任根的体检**：easytier 网络密钥是这张接纳面的信任根，轮换记录
//!   由运维在轮换收尾时写下，这个进程只读不写，把记录换算成年龄/是否超声明上限，
//!   暴露在 `/key-age` 与 `/metrics` 上。量不到就是量不到，不编 0——「抓不到读数」
//!   与「刚轮换完、年龄为 0」在告警里必须能分开。
//!
//! 读不到 node 列表时**关闸**（不接纳任何人）：算不出 peer − node 就发凭证，
//! 等于把「谁已经在群里」这个判断丢掉，已有节点会被重复接纳。

// file-axis: one-axis — 触发: `from_env` 读出的同一份配置；接纳端点与发现应答同一个进程、同生共死
use cog_core::contract::net::CONTENT_TYPE_JSON;
use cog_core::contract::observability::METRICS_PATH;
use std::collections::HashSet;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::discovery::{DISCOVERY_PORT, DISCOVERY_REQUEST};

/// 接纳端点的 HTTP 端口，与发现侧读同一个常量。
pub use crate::discovery::ADMISSION_PORT;

/// 一次请求头的读取上限。接纳请求只有一行请求行，给到 KiB 级足够，
/// 同时把「一直不发完头部」的连接挡在内存之外。
// cap: fixed — HTTP 请求行的结构上限，不是可调容量
pub const MAX_REQUEST_BYTES: usize = 8 * 1024;

/// 一个连接的读超时。
// cap: fixed — 接纳请求是一问一答；超过这个窗口不再等，释放连接
// keep: 没有上限时，一个只连不说的对端会占住连接直到它自己断开，后面新节点的入群请求全排在它后面
// wall: 等=对端把数据写进连接 / 等不到=这一次连接判失败，继续服务 / 续跑=admitter 循环不退出，下一次连接重新计
pub const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);

/// 等节点对象出现时两轮尝试之间的间隔。
///
/// 节点注册跟在 agent 启动之后，通常几秒内出现；间隔取秒级是为了让一分钟的
/// 等待窗口里有足够多轮，而不是每轮都打一次 `kubectl`。
// cap: fixed — 等待窗口（30 轮）与一次注册的典型延迟共同定；它不是可调容量
// keep: 没有间隔时循环变成忙等，一次入群会把 admitter 的单线程占满
// wall: 等=节点对象出现在 apiserver / 等不到=这一轮写失败，下一轮重试 / 续跑=每轮独立，窗口用完返回 false
pub(crate) const NODE_WAIT_INTERVAL: Duration = Duration::from_secs(2);

/// 节点等待窗口的轮数：两秒一轮，合起来约一分钟。
///
/// 报告在 agent 启动后立刻发出，节点注册跟在 agent 后面；一分钟覆盖一次
/// 慢启动，再长只会让 join 那一侧等一个不会来的答复。
// cap: fixed — 一分钟的等待窗口除以两秒一轮；两半一起构成协议的一条约定
// keep: 轮数去掉后循环没有收尾，placement 上报会一直占着连接
pub(crate) const NODE_APPEARANCE_ATTEMPTS: u32 = 30;

/// 默认的 peer 清单落点：运维面把 easytier 的 peer 列表写成这个形状。
///
/// 每行 `<peer_id> <addr>[,<addr>...]`，`#` 开头是注释。地址可以是 IPv4/IPv6，
/// 可带端口（端口会被忽略——身份判的是地址）。
pub const DEFAULT_PEERS_FILE: &str = "/var/lib/cogneva/admitter/peers";

/// 默认读取可信 peer 的命令。easytier 的 CLI 输出一张表，解析见
/// `parse_easytier_peers`；部署面把它经 PATH 或 `COGNEVA_ADMITTER_PEERS_CMD`
/// 指到实际二进制，代码不写死任何机器上的路径。
pub const DEFAULT_PEERS_CMD: &str = "easytier-cli peer";

/// 默认读取 node 列表的命令。k3s 的 server 节点自带 kubectl。
pub const DEFAULT_NODES_CMD: &str = "kubectl get nodes -o json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub id: String,
    pub addresses: Vec<IpAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeIdentity {
    pub name: String,
    pub addresses: Vec<IpAddr>,
}

/// 解析 peer 清单。格式错误只跳过那一行，不让一行坏数据挡住整张接纳面。
pub fn parse_peers(text: &str) -> Vec<Peer> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(id) = parts.next() else {
            continue;
        };
        let addresses = parts
            .flat_map(|field| field.split(','))
            .filter_map(parse_address)
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            continue;
        }
        out.push(Peer {
            id: id.to_string(),
            addresses,
        });
    }
    out
}

fn parse_address(raw: &str) -> Option<IpAddr> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // 带方括号的 IPv6 可带端口；裸地址直接解析。
    if let Some(inner) = raw.strip_prefix('[') {
        return inner.split_once(']')?.0.parse().ok();
    }
    if let Ok(addr) = raw.parse() {
        return Some(addr);
    }
    raw.rsplit_once(':')?.0.parse().ok()
}

/// 解析 easytier CLI 的 peer 表。
///
/// 只取有虚拟 IP 的行：`<ipv4/prefix>` 与 hostname 是身份，`relay`/`p2p`、
/// 延迟、流量都是读数不是判据。公共服务器那几行没有 IP，跳过。
pub fn parse_easytier_peers(text: &str) -> Vec<Peer> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // split('|') 在首尾各留一个空串：cells[1] 是 ipv4，cells[2] 是 hostname。
        if cells.len() < 4 {
            continue;
        }
        let Some(addr) = cells[1].split('/').next().filter(|a| !a.is_empty()) else {
            continue;
        };
        let Ok(addr) = addr.parse::<IpAddr>() else {
            continue;
        };
        let hostname = cells[2];
        if hostname.is_empty() || hostname == "hostname" {
            continue;
        }
        out.push(Peer {
            id: hostname.to_string(),
            addresses: vec![addr],
        });
    }
    out
}

/// 从 `kubectl get nodes -o json` 的 NodeList 里取节点身份。
pub fn parse_nodes(bytes: &[u8]) -> Option<Vec<NodeIdentity>> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let items = value.get("items")?.as_array()?;
    let mut out = Vec::new();
    for item in items {
        let name = item
            .pointer("/metadata/name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let addresses = item
            .pointer("/status/addresses")
            .and_then(|v| v.as_array())
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry.get("address").and_then(|v| v.as_str()))
                    .filter_map(|raw| raw.parse().ok())
                    .collect::<Vec<IpAddr>>()
            })
            .unwrap_or_default();
        out.push(NodeIdentity { name, addresses });
    }
    Some(out)
}

/// 候选 ＝ peer − node。名称或任一地址与已有 node 重合，就认为它已经是成员。
///
/// 只看地址重合比只看名称稳：peer id 可能是一串随机标识，node name 是主机名；
/// 而两者最终会在 `status.addresses` 上相遇。
pub fn candidates<'a>(peers: &'a [Peer], nodes: &[NodeIdentity]) -> Vec<&'a Peer> {
    let known_names: HashSet<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    let known_addrs: HashSet<IpAddr> = nodes
        .iter()
        .flat_map(|n| n.addresses.iter().copied())
        .collect();
    peers
        .iter()
        .filter(|peer| {
            !known_names.contains(peer.id.as_str())
                && !peer.addresses.iter().any(|addr| known_addrs.contains(addr))
        })
        .collect()
}

/// 来源地址对应的候选 peer：地址属于它，且它还没成为 node。
pub fn candidate_for_source<'a>(
    source: IpAddr,
    peers: &'a [Peer],
    nodes: &[NodeIdentity],
) -> Option<&'a Peer> {
    candidates(peers, nodes)
        .into_iter()
        .find(|peer| peer.addresses.contains(&source))
}

/// A site endpoint is the one value the node needs from the cluster before it
/// can write its own `registries.yaml`. It is a number, not a credential, so the
/// admitter can answer it without minting a kubeconfig for the joining node.
fn valid_site_name(site: &str) -> bool {
    !site.is_empty()
        && site
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '.')
}

async fn registry_endpoint(site: &str) -> Option<(String, String)> {
    if !valid_site_name(site) {
        return None;
    }
    let namespace = cog_core::topology::namespace();
    let output = tokio::process::Command::new("kubectl")
        .args([
            "get",
            "configmap",
            cog_core::topology::REGISTRY_SITES_CONFIGMAP,
            "-n",
            &namespace,
            "-o",
            "json",
        ])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let data = value.pointer("/data")?;
    let host = data
        .get("mirrorHost")
        .and_then(serde_json::Value::as_str)?
        .trim();
    if host.is_empty() {
        return None;
    }
    let endpoint = match data.get(site).and_then(serde_json::Value::as_str) {
        Some(endpoint) => endpoint,
        // A node's overlay name is not always its physical-site label: the
        // built-in worker peer is named `cogneva` but labels itself `worker`.
        // Resolve that one hop through the node label before giving up, so a
        // repeat join still finds the cache that already exists for its site.
        None => {
            let label = node_physical_site(site).await?;
            data.get(&label).and_then(serde_json::Value::as_str)?
        }
    };
    if endpoint.trim().is_empty() {
        return None;
    }
    Some((host.to_string(), endpoint.to_string()))
}

async fn node_physical_site(peer: &str) -> Option<String> {
    let output = tokio::process::Command::new("kubectl")
        .args(["get", "node", peer, "-o", crate::SITE_LABEL_JSONPATH])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let label = String::from_utf8_lossy(&output.stdout).trim().to_string();
    valid_site_name(&label).then_some(label)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl HttpResponse {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            content_type: CONTENT_TYPE_JSON,
            body: body.to_string(),
        }
    }

    /// 非 JSON 的应答面（现在是 /metrics 的 Prometheus 文本）从这一个口出，
    /// Content-Type 由调用方按应答的协议给。
    fn text(status: u16, content_type: &'static str, body: String) -> Self {
        Self {
            status,
            content_type,
            body,
        }
    }
}

/// What the admitter tells a joining node about the cluster it enters. Grouped
/// so the handler's argument list stays a request, not a bag of cluster facts.
pub struct ClusterFacts<'a> {
    pub server: &'a str,
    pub token: &'a str,
    /// The version the joining agent must install; `None` leaves the installer's
    /// default, which the joiner warns about.
    pub k3s_version: Option<&'a str>,
}

/// 一次接纳请求的判定。纯函数：地址、peer 清单、node 清单、server 与 token
/// 都从参数来，网络与进程只负责把它们递进来。
pub fn handle_join(
    method: &str,
    path: &str,
    source: IpAddr,
    peers: &[Peer],
    nodes: &[NodeIdentity],
    cluster: &ClusterFacts,
) -> HttpResponse {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    if method != "GET" || route != "/join-token" {
        return HttpResponse::json(404, serde_json::json!({"error": "not found"}));
    }
    let claimed = query_peer(query);
    let admitted = match claimed {
        // 稳定身份优先：peer 清单与 node 对象在 hostname 上相遇，来源地址在
        // LAN 直连时并不在清单里（清单记的是虚拟 IP）。
        Some(peer_id) => candidates(peers, nodes)
            .iter()
            .any(|peer| peer.id == peer_id),
        // 老调用不带身份：退回到来源地址绑定。
        None => candidate_for_source(source, peers, nodes).is_some(),
    };
    if !admitted {
        return HttpResponse::json(403, serde_json::json!({"error": "peer not admitted"}));
    }
    let mut body = serde_json::json!({"server": cluster.server, "token": cluster.token});
    if let Some(version) = cluster.k3s_version {
        body["k3s_version"] = serde_json::Value::String(version.to_string());
    }
    HttpResponse::json(200, body)
}

/// 从查询串里取 `peer`。查询只有这一两个字段，不引一个解析库。
pub fn query_peer(query: &str) -> Option<&str> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key == "peer" && !value.is_empty() {
            Some(value)
        } else {
            None
        }
    })
}

/// The placement a joining node reports: the site label and the two
/// annotations that make it visible to site rules.
///
/// The joining node cannot write these itself -- the Node authorizer does not
/// let a kubelet modify its own metadata -- while the admitter runs with the
/// server's admin rights. Every value is validated against the charset its
/// field needs before it reaches a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub peer: String,
    pub site: String,
    /// The physical site the peer's overlay hostname names. The role in `site`
    /// ("worker") is shared by every remote site; this value distinguishes
    /// site-a from site-b and is what the site-cache controller places by.
    pub physical_site: Option<String>,
    pub iface: String,
    pub subnet: String,
}

fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key && !value.is_empty()).then_some(value)
    })
}

/// Parse and validate a placement report. `None` when a field is missing or
/// carries anything outside its own charset; the caller refuses the report
/// rather than handing it to `kubectl`.
pub fn parse_placement(query: &str) -> Option<Placement> {
    let allowed = |value: &str, extra: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    let peer = query_value(query, "peer")?;
    let site = query_value(query, "site")?;
    let physical_site = query_value(query, "physical");
    let iface = query_value(query, "iface")?;
    let subnet = query_value(query, "subnet")?;
    if !allowed(peer, ".-")
        || !allowed(site, "-")
        || !allowed(iface, "_.")
        || !allowed(subnet, "./")
    {
        return None;
    }
    if physical_site.is_some_and(|value| !allowed(value, ".-")) {
        return None;
    }
    Some(Placement {
        peer: peer.to_string(),
        site: site.to_string(),
        physical_site: physical_site.map(str::to_string),
        iface: iface.to_string(),
        subnet: subnet.to_string(),
    })
}

/// Write the placement onto the node, waiting up to a minute for the node
/// object to appear: the report is sent right after the agent starts, and the
/// registration follows the agent.
async fn apply_placement(placement: &Placement) -> bool {
    let annotate = format!(
        "kubectl annotate node {} cogneva.site={} cogneva.io/iface={} cogneva.io/subnet={} --overwrite",
        placement.peer, placement.site, placement.iface, placement.subnet
    );
    let mut label = format!(
        "kubectl label node {} cogneva.site={}",
        placement.peer, placement.site
    );
    if let Some(physical_site) = placement.physical_site.as_deref() {
        label.push_str(&format!(" cogneva.io/site={physical_site}"));
    }
    label.push_str(" --overwrite");
    for _ in 0..NODE_APPEARANCE_ATTEMPTS {
        let annotated = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(&annotate)
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        let labelled = tokio::process::Command::new("sh")
            .arg("-c")
            .arg(&label)
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        if annotated && labelled {
            return true;
        }
        tokio::time::sleep(NODE_WAIT_INTERVAL).await;
    }
    false
}

/// 发现协议的应答：只认带版本的请求，答 server 地址。
pub fn discover_reply(request: &[u8], server: &str) -> Option<String> {
    if request != DISCOVERY_REQUEST {
        return None;
    }
    Some(serde_json::json!({"server": server}).to_string())
}

/// 集群侧常驻单元的正文。
///
/// `COGNEVA_ADMIT_SERVER` 是新节点应当使用的地址：这里取本节点的 InternalIP，
/// 也就是 apiserver 自己认得的那个地址，不另猜一块网卡。peer 源先按 PATH 找
/// `easytier-cli`；找不到时 admitter 会退回运维面写的文件。
pub fn systemd_unit(server: &str, peers_cmd: &str) -> String {
    format!(
        "[Unit]\n\
         Description=Cogneva zero-touch admission (discovery + join tokens)\n\
         After=network-online.target k3s.service\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Environment=\"COGNEVA_ADMIT_SERVER={server}\"\n\
         Environment=\"COGNEVA_ADMITTER_PEERS_CMD={peers_cmd}\"\n\
         ExecStart=/usr/local/bin/cogneva-bootstrap admitter\n\
         Restart=always\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n"
    )
}

pub struct Config {
    pub server: String,
    pub token: String,
    /// The k3s version this site runs, read from the server's own binary. The
    /// joining agent must install the same one; the apiserver's `/version` is
    /// not anonymous, so a blank machine cannot read it itself.
    pub k3s_version: Option<String>,
    pub peers_file: PathBuf,
    pub peers_cmd: String,
    pub nodes_cmd: String,
    pub key_rotation_file: PathBuf,
    pub key_max_age_seconds: u64,
    pub http_port: u16,
    pub udp_port: u16,
}

impl Config {
    /// 从环境读配置。`COGNEVA_ADMIT_SERVER` 必须显式给：admitter 在哪个地址上
    /// 被新节点看见，只有部署它的那一层知道（站内 LAN 地址还是 overlay 地址）。
    pub fn from_env() -> Result<Self> {
        let server = std::env::var("COGNEVA_ADMIT_SERVER")
            .context("admitter 需要 COGNEVA_ADMIT_SERVER（新节点应使用的 server 地址）")?;
        let token = std::fs::read_to_string(
            std::env::var("COGNEVA_ADMIT_TOKEN_FILE")
                .unwrap_or_else(|_| "/var/lib/rancher/k3s/server/node-token".into()),
        )
        .context("admitter 读不到 server 的 node-token")?
        .trim()
        .to_string();
        Ok(Self {
            server,
            token,
            k3s_version: k3s_version_from_binary(),
            peers_file: std::env::var("COGNEVA_ADMITTER_PEERS_FILE")
                .unwrap_or_else(|_| DEFAULT_PEERS_FILE.into())
                .into(),
            peers_cmd: std::env::var("COGNEVA_ADMITTER_PEERS_CMD")
                .unwrap_or_else(|_| DEFAULT_PEERS_CMD.into()),
            nodes_cmd: std::env::var("COGNEVA_ADMITTER_NODES_CMD")
                .unwrap_or_else(|_| DEFAULT_NODES_CMD.into()),
            // 密钥年龄面读哪份记录、按哪个声明上限判超限：环境覆盖优先，值非法时
            // 退回缺省，而不是让进程起不来——接纳面停了的代价远高于按缺省界读数。
            key_rotation_file: std::env::var("COGNEVA_ADMITTER_KEY_ROTATION_FILE")
                .unwrap_or_else(|_| DEFAULT_KEY_ROTATION_FILE.into())
                .into(),
            key_max_age_seconds: std::env::var("COGNEVA_ADMITTER_KEY_MAX_AGE_SECS")
                .ok()
                .and_then(|raw| raw.parse().ok())
                .unwrap_or(DEFAULT_KEY_MAX_AGE_SECS),
            http_port: ADMISSION_PORT,
            udp_port: DISCOVERY_PORT,
        })
    }
}

/// The k3s version this server runs, from its own binary: `k3s --version`
/// prints `k3s version v1.36.4+k3s1 (hash)`. `None` when the binary cannot be
/// read; the joiner then falls back to the installer's default and warns.
fn k3s_version_from_binary() -> Option<String> {
    let out = std::process::Command::new("k3s")
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .find(|word| word.starts_with('v') && word.contains('.'))
        .map(|word| word.trim_matches(|c| c == '(' || c == ')').to_string())
}

/// 轮换记录的默认落点：运维在轮换收尾时把记录写成这个文件，admitter 只读不写。
/// `COGNEVA_ADMITTER_KEY_ROTATION_FILE` 可以把读数指到别处（演练常用）。
pub const DEFAULT_KEY_ROTATION_FILE: &str = "/var/lib/cogneva/admitter/key-rotation.json";

/// 记录在文件里没写 `policy_max_seconds` 时用的声明上限（秒）。
// cap: fixed — 策略声明的缺省界：年龄判据两侧都得有界，缺省按一季一换的节奏定；不是容量界
// keep: 没有缺省界时「超限」这一侧没有判据，密钥可以无限期不轮换而读数不吭声
const DEFAULT_KEY_MAX_AGE_SECS: u64 = 90 * 24 * 60 * 60;

/// Prometheus 文本暴露格式的协议版本，抓取端按它解析应答体。
// cap: fixed — exposition 格式的协议常量，随格式走，不是可调参数
const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// 序列名只在这一处拼写：metrics 应答与对着它写告警规则的人读的是同一份字面量。
pub const METRIC_KEY_PRESENT: &str = "cogneva_easytier_key_present";
pub const METRIC_KEY_AGE_SECONDS: &str = "cogneva_easytier_key_age_seconds";
pub const METRIC_KEY_ROTATION_TS: &str = "cogneva_easytier_key_rotation_timestamp_seconds";
pub const METRIC_KEY_OVERDUE: &str = "cogneva_easytier_key_overdue";

/// 轮换记录：最后轮换时刻 + 策略上限 + 可选备注。时刻以 unix 秒为正字，
/// 记录文件可以写 `rotated_at_unix`（整数）或 `rotated_at`（RFC3339 字符串）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRotationRecord {
    pub rotated_at_unix: i64,
    pub policy_max_seconds: Option<u64>,
    pub note: Option<String>,
}

/// 量不到的三种原因，与「年龄为 0」彻底分开：这三种情况里年龄根本不存在。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmeasurableReason {
    /// 记录文件不存在或读不进（权限、目录不在）。
    Missing,
    /// 文件在但解不开：坏 JSON、缺时刻、时刻非法。
    Malformed,
    /// 记录的时刻在本机时钟的未来。负年龄按「量不到」报，不按 0 报。
    ClockBehind,
}

impl UnmeasurableReason {
    /// 机器可读的原因名，进 JSON 应答与日志。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Malformed => "malformed",
            Self::ClockBehind => "clock-behind",
        }
    }
}

/// 一次密钥年龄读数。easytier 网络密钥是 admitter 的信任根，「信任根多久没换了」
/// 是安全读数：量不到时必须能被调用方认成「没有读数」，绝不能坍缩成 0。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAgeStatus {
    /// 没有读数。`rotated_at_unix` 只在「坏在时刻在未来」时携带那个未来时刻，
    /// 另外两种原因里文件根本没给出一个可用时刻，没什么可报的。
    Unmeasurable {
        reason: UnmeasurableReason,
        rotated_at_unix: Option<i64>,
    },
    /// 读数成立：时刻、年龄、算超限用的声明上限、是否超限。
    Measured {
        rotated_at_unix: i64,
        age_seconds: u64,
        policy_max_seconds: u64,
        overdue: bool,
    },
}

/// 解析轮换记录。坏 JSON、不是对象、两种时刻字段都缺或非法，一律 `None`：
/// 解析层只分「解得开 / 解不开」，「这算哪种量不到」由调用方按原因细分。
pub fn parse_rotation_record(bytes: &[u8]) -> Option<KeyRotationRecord> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if !value.is_object() {
        return None;
    }
    // 整数格优先；整数格被写成字符串之类时退回 RFC3339 那一格，而不是整份作废。
    let rotated_at_unix = value
        .get("rotated_at_unix")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            value
                .get("rotated_at")
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp())
        })
        .filter(|ts| *ts >= 0)?;
    Some(KeyRotationRecord {
        rotated_at_unix,
        policy_max_seconds: value.get("policy_max_seconds").and_then(|v| v.as_u64()),
        note: value
            .get("note")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    })
}

/// 由记录与时钟读数算年龄、是否超声明上限。纯函数：`now_unix` 从参数来，
/// 测试能把钟钉住。记录没写上限时用 `fallback_policy_max_seconds`（调用方的
/// 声明缺省）——「两侧都有界」这一半规则不因记录缺字段而消失。
pub fn evaluate_key_age(
    record: &KeyRotationRecord,
    now_unix: i64,
    fallback_policy_max_seconds: u64,
) -> KeyAgeStatus {
    let policy_max_seconds = record
        .policy_max_seconds
        .unwrap_or(fallback_policy_max_seconds);
    let Some(age) = now_unix.checked_sub(record.rotated_at_unix) else {
        return KeyAgeStatus::Unmeasurable {
            reason: UnmeasurableReason::ClockBehind,
            rotated_at_unix: Some(record.rotated_at_unix),
        };
    };
    if age < 0 {
        return KeyAgeStatus::Unmeasurable {
            reason: UnmeasurableReason::ClockBehind,
            rotated_at_unix: Some(record.rotated_at_unix),
        };
    }
    let age_seconds = age as u64;
    KeyAgeStatus::Measured {
        rotated_at_unix: record.rotated_at_unix,
        age_seconds,
        policy_max_seconds,
        overdue: age_seconds > policy_max_seconds,
    }
}

/// 读记录文件并归类读数：文件读不进是 Missing，解不开是 Malformed。
fn read_key_age_status(
    path: &std::path::Path,
    fallback_policy_max_seconds: u64,
    now_unix: i64,
) -> KeyAgeStatus {
    let Ok(bytes) = std::fs::read(path) else {
        return KeyAgeStatus::Unmeasurable {
            reason: UnmeasurableReason::Missing,
            rotated_at_unix: None,
        };
    };
    match parse_rotation_record(&bytes) {
        Some(record) => evaluate_key_age(&record, now_unix, fallback_policy_max_seconds),
        None => KeyAgeStatus::Unmeasurable {
            reason: UnmeasurableReason::Malformed,
            rotated_at_unix: None,
        },
    }
}

/// unix 秒渲染成 UTC RFC3339（整秒精度）。chrono 表示范围装不下的值
/// （坏记录里读出来的）退回数字本身，不编一个时刻。
fn format_unix_rfc3339(unix_seconds: i64) -> String {
    chrono::DateTime::from_timestamp(unix_seconds, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| format!("{unix_seconds}"))
}

/// 每次读到记录都在日志里留一行带 `rotated_at` 与年龄的读数；量不到留原因。
/// 验收与排障都要从日志对上「最后轮换时间」，所以每读必记，不缓存。
fn log_key_age_status(status: &KeyAgeStatus) {
    match status {
        KeyAgeStatus::Measured {
            rotated_at_unix,
            age_seconds,
            policy_max_seconds,
            overdue,
        } => {
            let rotated_at = format_unix_rfc3339(*rotated_at_unix);
            if *overdue {
                tracing::warn!(
                    rotated_at = %rotated_at,
                    rotated_at_unix = *rotated_at_unix,
                    age_seconds = *age_seconds,
                    policy_max_seconds = *policy_max_seconds,
                    "easytier 密钥年龄超过声明上限，该轮换"
                );
            } else {
                tracing::info!(
                    rotated_at = %rotated_at,
                    rotated_at_unix = *rotated_at_unix,
                    age_seconds = *age_seconds,
                    policy_max_seconds = *policy_max_seconds,
                    "easytier 密钥年龄读数"
                );
            }
        }
        KeyAgeStatus::Unmeasurable {
            reason,
            rotated_at_unix,
        } => {
            if let Some(ts) = rotated_at_unix {
                tracing::warn!(
                    reason = reason.as_str(),
                    rotated_at = %format_unix_rfc3339(*ts),
                    rotated_at_unix = *ts,
                    "easytier 密钥年龄量不到：记录时刻在本机时钟的未来"
                );
            } else {
                tracing::warn!(reason = reason.as_str(), "easytier 密钥年龄量不到");
            }
        }
    }
}

/// 端点与启动路径共用的读数入口：现场读一次、记一行日志。
fn key_age_status(config: &Config) -> KeyAgeStatus {
    let status = read_key_age_status(
        &config.key_rotation_file,
        config.key_max_age_seconds,
        chrono::Utc::now().timestamp(),
    );
    log_key_age_status(&status);
    status
}

/// `/key-age` 的应答体。量到时给全五个字段；量不到只给 `present: false`、
/// 原因与声明上限——`age_seconds` 与 `rotated_at` 整体缺席：编 0 会让「从没
/// 轮换过」与「刚轮换完」在告警里无法区分。
pub fn key_age_body(status: &KeyAgeStatus, fallback_policy_max_seconds: u64) -> serde_json::Value {
    match status {
        KeyAgeStatus::Measured {
            rotated_at_unix,
            age_seconds,
            policy_max_seconds,
            overdue,
        } => serde_json::json!({
            "present": true,
            "rotated_at": format_unix_rfc3339(*rotated_at_unix),
            "rotated_at_unix": rotated_at_unix,
            "age_seconds": age_seconds,
            "policy_max_seconds": policy_max_seconds,
            "overdue": overdue,
        }),
        KeyAgeStatus::Unmeasurable { reason, .. } => serde_json::json!({
            "present": false,
            "reason": reason.as_str(),
            "policy_max_seconds": fallback_policy_max_seconds,
        }),
    }
}

/// `/metrics` 的应答体（Prometheus 文本）。量不到时不发年龄与时点序列，
/// 只发 `key_present 0`：抓取侧要把「抓不到」与「真的刚轮换完（年龄为 0）」
/// 分开，这是这只读数能不能当告警源的底线。
pub fn key_metrics_text(status: &KeyAgeStatus) -> String {
    let mut out = format!(
        "# HELP {METRIC_KEY_PRESENT} Whether the rotation record was readable at scrape time: 1 measured, 0 unmeasurable (absence of signal, not zero age).\n\
         # TYPE {METRIC_KEY_PRESENT} gauge\n"
    );
    match status {
        KeyAgeStatus::Measured { .. } => out.push_str(&format!("{METRIC_KEY_PRESENT} 1\n")),
        KeyAgeStatus::Unmeasurable { .. } => out.push_str(&format!("{METRIC_KEY_PRESENT} 0\n")),
    }
    if let KeyAgeStatus::Measured {
        rotated_at_unix,
        age_seconds,
        overdue,
        ..
    } = status
    {
        out.push_str(&format!(
            "# HELP {METRIC_KEY_AGE_SECONDS} Seconds since the last EasyTier network key rotation; only emitted while a reading exists.\n\
             # TYPE {METRIC_KEY_AGE_SECONDS} gauge\n\
             {METRIC_KEY_AGE_SECONDS} {age_seconds}\n"
        ));
        out.push_str(&format!(
            "# HELP {METRIC_KEY_ROTATION_TS} Unix time of the last EasyTier network key rotation.\n\
             # TYPE {METRIC_KEY_ROTATION_TS} gauge\n\
             {METRIC_KEY_ROTATION_TS} {rotated_at_unix}\n"
        ));
        out.push_str(&format!(
            "# HELP {METRIC_KEY_OVERDUE} 1 when the key age exceeds the declared policy maximum.\n\
             # TYPE {METRIC_KEY_OVERDUE} gauge\n\
             {METRIC_KEY_OVERDUE} {}\n",
            u8::from(*overdue)
        ));
    }
    out
}

async fn run_capture(cmd: &str) -> Option<String> {
    // wall: 等=本机一条采集命令的输出 / 等不到=返回 None，这一拍读不到节点 / 续跑=admitter 下一拍重跑
    let output = tokio::time::timeout(
        CONNECTION_TIMEOUT,
        tokio::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// The service's PATH is not the login shell's: on hosts where EasyTier was
/// unpacked next to its daemon, `easytier-cli` is not on it and the bare
/// command in the unit fails, which makes the whole membership read come back
/// empty and every join answer 503. When the configured command names the CLI
/// by its bare name, ask the running daemon where it lives and run that path.
fn names_the_cli_by_bare_name(cmd: &str) -> bool {
    cmd.split_whitespace()
        .next()
        .and_then(|program| program.rsplit('/').next())
        == Some("easytier-cli")
}

/// `easytier-cli peer` with its first word replaced by the discovered path.
fn with_program(cmd: &str, program: &str) -> String {
    match cmd.split_once(char::is_whitespace) {
        Some((_, rest)) => format!("{program} {rest}"),
        None => program.to_string(),
    }
}

/// The CLI beside a daemon executable, if this host keeps them together.
fn cli_beside_exe(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    if exe.file_name()? != std::ffi::OsStr::new("easytier-core") {
        return None;
    }
    let cli = exe.parent()?.join("easytier-cli");
    cli.is_file().then_some(cli)
}

/// Walk `/proc` for the running EasyTier daemon and take the CLI beside it.
fn discover_running_cli() -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir("/proc").ok()? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(exe) = std::fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        if let Some(cli) = cli_beside_exe(&exe) {
            return Some(cli);
        }
    }
    None
}

/// peer 清单从现场读：先问 easytier CLI，失败才退回运维面写的文件。
/// 两处都读不到返回 None——空集合会让所有 peer 都成候选，所以调用方
/// 必须把「读不到」与「读到了空」分开。
async fn read_peers(config: &Config) -> Option<Vec<Peer>> {
    if let Some(text) = run_capture(&config.peers_cmd).await {
        let peers = parse_easytier_peers(&text);
        if !peers.is_empty() {
            return Some(peers);
        }
    }
    if names_the_cli_by_bare_name(&config.peers_cmd) {
        if let Some(cli) = discover_running_cli() {
            let cmd = with_program(&config.peers_cmd, &cli.to_string_lossy());
            if let Some(text) = run_capture(&cmd).await {
                let peers = parse_easytier_peers(&text);
                if !peers.is_empty() {
                    return Some(peers);
                }
            }
        }
    }
    std::fs::read_to_string(&config.peers_file)
        .ok()
        .map(|text| parse_peers(&text))
}

async fn read_nodes(cmd: &str) -> Option<Vec<NodeIdentity>> {
    // wall: 等=本机一条节点清单命令的输出 / 等不到=返回 None，这一拍读不到同伴 / 续跑=admitter 下一拍重跑
    let output = tokio::time::timeout(
        CONNECTION_TIMEOUT,
        tokio::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_nodes(&output.stdout)
}

fn response_bytes(response: &HttpResponse) -> Vec<u8> {
    let reason = match response.status {
        200 => "OK",
        403 => "Forbidden",
        _ => "Not Found",
    };
    format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response.status,
        response.content_type,
        response.body.len(),
        response.body
    )
    .into_bytes()
}

async fn serve_connection(mut stream: tokio::net::TcpStream, config: &Config) {
    let mut buf = vec![0u8; MAX_REQUEST_BYTES];
    // wall: 等=对端把数据写进这条连接 / 等不到=这一次连接结束 / 续跑=服务循环不退出，下一次连接重新计
    let read = match tokio::time::timeout(CONNECTION_TIMEOUT, stream.readable()).await {
        Ok(Ok(())) => match stream.try_read(&mut buf) {
            Ok(n) => n,
            Err(_) => return,
        },
        _ => return,
    };
    let request = String::from_utf8_lossy(&buf[..read]);
    let mut parts = request
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let source = stream
        .peer_addr()
        .map(|addr| addr.ip())
        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));

    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let response = match (method, route) {
        // 密钥年龄面不依赖成员清单：peer/node 读不到时这两只读数也必须答得出来，
        // 否则接纳面一故障，密钥体检会被一起拖哑。
        ("GET", "/key-age") => HttpResponse::json(
            200,
            key_age_body(&key_age_status(config), config.key_max_age_seconds),
        ),
        ("GET", METRICS_PATH) => HttpResponse::text(
            200,
            PROMETHEUS_CONTENT_TYPE,
            key_metrics_text(&key_age_status(config)),
        ),
        // 加入的节点没有改自己 Node 对象的权限，admitter 有：它把节点报告的
        // site/iface/subnet 写上去，节点对象还没出现时最多等一分钟。
        ("GET", "/record-placement") => match parse_placement(query) {
            Some(placement) if apply_placement(&placement).await => {
                HttpResponse::json(200, serde_json::json!({"recorded": placement.peer}))
            }
            Some(placement) => HttpResponse::json(
                504,
                serde_json::json!({"error": "node not registered", "peer": placement.peer}),
            ),
            None => HttpResponse::json(400, serde_json::json!({"error": "bad placement"})),
        },
        // The node's registries.yaml is not a cluster credential: it only needs
        // the site's NodePort. The admitter reads the chart's endpoint table so
        // a cache created after the join can still be picked up on a repeat
        // bootstrap run.
        ("GET", "/registry-endpoint") => match query_value(query, "site") {
            Some(site) if valid_site_name(site) => match registry_endpoint(site).await {
                Some((host, endpoint)) => HttpResponse::json(
                    200,
                    serde_json::json!({"site": site, "host": host, "endpoint": endpoint}),
                ),
                None => HttpResponse::json(
                    404,
                    serde_json::json!({"error": "no endpoint for site", "site": site}),
                ),
            },
            _ => HttpResponse::json(400, serde_json::json!({"error": "bad site"})),
        },
        _ => {
            let (Some(peers), Some(nodes)) = (
                read_peers(config).await,
                read_nodes(&config.nodes_cmd).await,
            ) else {
                let response =
                    HttpResponse::json(503, serde_json::json!({"error": "membership unavailable"}));
                let _ =
                    tokio::io::AsyncWriteExt::write_all(&mut stream, &response_bytes(&response))
                        .await;
                return;
            };
            handle_join(
                method,
                path,
                source,
                &peers,
                &nodes,
                &ClusterFacts {
                    server: &config.server,
                    token: &config.token,
                    k3s_version: config.k3s_version.as_deref(),
                },
            )
        }
    };
    let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &response_bytes(&response)).await;
}

async fn serve_http(listener: tokio::net::TcpListener, config: std::sync::Arc<Config>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let config = config.clone();
        tokio::spawn(async move { serve_connection(stream, &config).await });
    }
}

async fn serve_udp(socket: tokio::net::UdpSocket, server: String) {
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else {
            continue;
        };
        if let Some(reply) = discover_reply(&buf[..n], &server) {
            let _ = socket.send_to(reply.as_bytes(), from).await;
        }
    }
}

/// 绑端口并起两个循环。返回实际绑定的地址（端口传 0 时由内核分配，测试用）。
pub async fn spawn(config: Config) -> Result<(std::net::SocketAddr, std::net::SocketAddr)> {
    // 启动即留一行密钥年龄读数：进程起来后第一个翻日志的人就能看到「最后轮换时间」，
    // 不必等第一次抓取。
    key_age_status(&config);
    let config = std::sync::Arc::new(config);
    let http = tokio::net::TcpListener::bind(("0.0.0.0", config.http_port))
        .await
        .context("admitter 绑定 HTTP 端口失败")?;
    let udp = tokio::net::UdpSocket::bind(("0.0.0.0", config.udp_port))
        .await
        .context("admitter 绑定发现端口失败")?;
    let http_addr = http.local_addr()?;
    let udp_addr = udp.local_addr()?;

    let http_config = config.clone();
    tokio::spawn(async move { serve_http(http, http_config).await });
    let server = config.server.clone();
    tokio::spawn(async move { serve_udp(udp, server).await });
    Ok((http_addr, udp_addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(id: &str, addr: &str) -> Peer {
        Peer {
            id: id.into(),
            addresses: vec![addr.parse().unwrap()],
        }
    }

    fn node(name: &str, addr: &str) -> NodeIdentity {
        NodeIdentity {
            name: name.into(),
            addresses: vec![addr.parse().unwrap()],
        }
    }

    #[test]
    fn the_unit_carries_the_address_a_new_node_should_use() {
        let unit = systemd_unit("https://192.0.2.34:6443", "easytier-cli peer");
        assert!(unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap admitter"));
        assert!(unit.contains("COGNEVA_ADMIT_SERVER=https://192.0.2.34:6443"));
        assert!(unit.contains("COGNEVA_ADMITTER_PEERS_CMD=easytier-cli peer"));
        assert!(unit.contains("WantedBy=multi-user.target"));
        assert!(unit.contains("Restart=always"));
    }

    #[test]
    fn the_cli_is_discovered_beside_the_daemon_when_it_is_not_on_the_path() {
        assert!(names_the_cli_by_bare_name("easytier-cli peer"));
        assert!(names_the_cli_by_bare_name(
            "/usr/local/bin/easytier-cli peer"
        ));
        assert!(!names_the_cli_by_bare_name("false"));
        assert!(!names_the_cli_by_bare_name("kubectl get nodes"));
        assert_eq!(
            with_program("easytier-cli peer", "/opt/easytier/easytier-cli"),
            "/opt/easytier/easytier-cli peer"
        );
        assert_eq!(
            with_program("easytier-cli", "/opt/easytier/easytier-cli"),
            "/opt/easytier/easytier-cli"
        );

        let dir = std::env::temp_dir().join(format!("admitter-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = dir.join("easytier-core");
        let cli = dir.join("easytier-cli");
        std::fs::write(&core, b"").unwrap();
        assert_eq!(
            cli_beside_exe(&core),
            None,
            "a daemon without its CLI has none"
        );
        std::fs::write(&cli, b"").unwrap();
        assert_eq!(cli_beside_exe(&core), Some(cli.clone()));
        assert_eq!(cli_beside_exe(&dir.join("other-binary")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_peer_file_line_carries_an_identity_and_its_addresses() {
        let peers = parse_peers(
            "# comment\nhost-a 192.0.2.34,198.51.100.34\nbad-line-without-address\nhost-b [fd00::2]:6443\n",
        );
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].id, "host-a");
        assert_eq!(peers[0].addresses.len(), 2);
        assert_eq!(peers[1].addresses[0], "fd00::2".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn the_easytier_table_yields_peers_with_virtual_addresses() {
        let table = "\
| ipv4            | hostname | cost | lat(ms) |
|-----------------|----------|------|---------|
| 198.51.100.4/24 | host-a    | Local| -       |
|                 | PublicServer_x | p2p | 17.11 |
| 198.51.100.6/24 | host-b    | relay(2) | 40.00 |
";
        let peers = parse_easytier_peers(table);
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].id, "host-a");
        assert_eq!(
            peers[0].addresses[0],
            "198.51.100.4".parse::<IpAddr>().unwrap()
        );
        assert_eq!(peers[1].id, "host-b");
    }

    #[test]
    fn a_claimed_peer_is_matched_by_its_stable_name() {
        let peers = vec![peer("peer-x", "198.51.100.9")];
        let response = handle_join(
            "GET",
            "/join-token?peer=peer-x",
            "192.0.2.45".parse().unwrap(),
            &peers,
            &[],
            &ClusterFacts {
                server: "https://s:6443",
                token: "t",
                k3s_version: None,
            },
        );
        assert_eq!(response.status, 200);
        // 名字不在 peer 清单里：拒绝，哪怕来源地址碰巧对一个 peer。
        let response = handle_join(
            "GET",
            "/join-token?peer=stranger",
            "198.51.100.9".parse().unwrap(),
            &peers,
            &[],
            &ClusterFacts {
                server: "https://s:6443",
                token: "t",
                k3s_version: None,
            },
        );
        assert_eq!(response.status, 403);
        assert_eq!(query_peer("a=1&peer=peer-x"), Some("peer-x"));
        assert_eq!(query_peer("peer="), None);
    }

    #[test]
    fn a_node_list_yields_names_and_status_addresses() {
        let json = br#"{"items":[
            {"metadata":{"name":"cogneva"},"status":{"addresses":[{"type":"InternalIP","address":"198.51.100.1"}]}}
        ]}"#;
        let nodes = parse_nodes(json).unwrap();
        assert_eq!(nodes, vec![node("cogneva", "198.51.100.1")]);
    }

    #[test]
    fn a_peer_that_is_already_a_node_is_not_a_candidate_by_name_or_address() {
        let peers = vec![
            peer("host-a", "192.0.2.34"),
            peer("renamed", "192.0.2.78"),
            peer("fresh", "192.0.2.45"),
        ];
        let nodes = vec![node("host-a", "192.0.2.34")];
        let got: Vec<_> = candidates(&peers, &nodes)
            .into_iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(got, vec!["renamed", "fresh"]);
    }

    #[test]
    fn the_source_address_is_what_binds_a_request_to_a_peer() {
        let peers = vec![peer("fresh", "192.0.2.45")];
        let nodes = vec![node("host-a", "192.0.2.34")];
        assert_eq!(
            candidate_for_source("192.0.2.45".parse().unwrap(), &peers, &nodes)
                .map(|p| p.id.as_str()),
            Some("fresh")
        );
        assert!(candidate_for_source("192.0.2.99".parse().unwrap(), &peers, &nodes).is_none());
    }

    /// A placement report carries five values that become command arguments:
    /// anything outside a field's own charset is refused, not quoted.
    #[test]
    fn a_placement_report_is_validated_before_it_reaches_a_command_line() {
        let placement = parse_placement(
            "peer=worker-b&site=worker&physical=site-a&iface=tun0&subnet=198.51.100.0/24",
        )
        .unwrap();
        assert_eq!(placement.peer, "worker-b");
        assert_eq!(placement.site, "worker");
        assert_eq!(placement.physical_site.as_deref(), Some("site-a"));
        assert_eq!(placement.iface, "tun0");
        assert_eq!(placement.subnet, "198.51.100.0/24");
        assert!(parse_placement("peer=a;b&site=w&iface=i&subnet=1.2.3.0/24").is_none());
        assert!(parse_placement("peer=a&site=w&physical=a;b&iface=i&subnet=1.2.3.0/24").is_none());
        assert!(parse_placement("peer=a&site=w&iface=i").is_none());
        assert!(parse_placement("peer=a&site=w&iface=i&subnet=").is_none());
    }

    #[test]
    fn a_new_peer_gets_the_token_and_the_server() {
        let response = handle_join(
            "GET",
            "/join-token",
            "192.0.2.45".parse().unwrap(),
            &[peer("fresh", "192.0.2.45")],
            &[],
            &ClusterFacts {
                server: "https://192.0.2.34:6443",
                token: "K10abc::server:def",
                k3s_version: Some("v1.36.4+k3s1"),
            },
        );
        assert_eq!(response.status, 200);
        let body: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        assert_eq!(body["token"], "K10abc::server:def");
        assert_eq!(body["server"], "https://192.0.2.34:6443");
        // The joiner installs the version this site runs; the apiserver's
        // /version is not anonymous, so this reply is where it comes from.
        assert_eq!(body["k3s_version"], "v1.36.4+k3s1");
    }

    #[test]
    fn a_peer_that_already_joined_is_refused_after_it_appears_as_a_node() {
        let peers = vec![peer("fresh", "192.0.2.45")];
        let nodes = vec![node("fresh", "192.0.2.45")];
        let response = handle_join(
            "GET",
            "/join-token",
            "192.0.2.45".parse().unwrap(),
            &peers,
            &nodes,
            &ClusterFacts {
                server: "https://s:6443",
                token: "t",
                k3s_version: None,
            },
        );
        assert_eq!(response.status, 403);
    }

    #[test]
    fn a_source_outside_the_trusted_network_is_refused() {
        let response = handle_join(
            "GET",
            "/join-token",
            "203.0.113.7".parse().unwrap(),
            &[peer("fresh", "192.0.2.45")],
            &[],
            &ClusterFacts {
                server: "https://s:6443",
                token: "t",
                k3s_version: None,
            },
        );
        assert_eq!(response.status, 403);
    }

    #[test]
    fn only_the_discovery_request_gets_a_lan_answer() {
        assert_eq!(
            discover_reply(DISCOVERY_REQUEST, "https://10.0.0.1:6443"),
            Some(r#"{"server":"https://10.0.0.1:6443"}"#.to_string())
        );
        assert_eq!(discover_reply(b"GET / HTTP/1.1\r\n", "https://x"), None);
    }

    #[tokio::test]
    async fn the_http_endpoint_answers_a_bound_peer_over_a_real_socket() {
        let dir = std::env::temp_dir().join(format!("admitter-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let peers_file = dir.join("peers");
        std::fs::write(&peers_file, "fresh 127.0.0.1\n").unwrap();
        let (http_addr, _) = spawn(Config {
            server: "https://10.0.0.1:6443".into(),
            token: "K10test".into(),
            k3s_version: Some("v1.36.4+k3s1".to_string()),
            peers_file,
            peers_cmd: "false".into(),
            nodes_cmd: "printf '{\"items\":[]}'".into(),
            key_rotation_file: dir.join("key-rotation.json"),
            key_max_age_seconds: 90 * 24 * 60 * 60,
            http_port: 0,
            udp_port: 0,
        })
        .await
        .unwrap();

        let response = reqwest::get(format!("http://{http_addr}/join-token"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["token"], "K10test");
    }

    #[test]
    fn a_rotation_record_parses_unix_and_rfc3339_timestamps() {
        let from_unix = parse_rotation_record(
            br#"{"rotated_at_unix": 1700000000, "policy_max_seconds": 3600, "note": "drill"}"#,
        )
        .unwrap();
        assert_eq!(from_unix.rotated_at_unix, 1_700_000_000);
        assert_eq!(from_unix.policy_max_seconds, Some(3600));
        assert_eq!(from_unix.note.as_deref(), Some("drill"));

        let from_rfc3339 =
            parse_rotation_record(br#"{"rotated_at": "2023-11-14T22:13:20Z"}"#).unwrap();
        assert_eq!(from_rfc3339.rotated_at_unix, 1_700_000_000);
        assert_eq!(from_rfc3339.policy_max_seconds, None);
        assert_eq!(from_rfc3339.note, None);

        // 整数格被写成字符串时退回 RFC3339 那一格，而不是整份作废。
        let mixed = parse_rotation_record(
            br#"{"rotated_at_unix": "1700000000", "rotated_at": "2023-11-14T22:13:20Z"}"#,
        )
        .unwrap();
        assert_eq!(mixed.rotated_at_unix, 1_700_000_000);
    }

    #[test]
    fn a_broken_rotation_record_is_unparseable_not_a_zero_timestamp() {
        assert!(parse_rotation_record(b"not json").is_none());
        assert!(parse_rotation_record(b"[1,2]").is_none());
        assert!(parse_rotation_record(b"{}").is_none());
        // 1970 年之前的时刻不是这份记录能表达的东西。
        assert!(parse_rotation_record(br#"{"rotated_at_unix": -5}"#).is_none());
        assert!(parse_rotation_record(br#"{"rotated_at": "yesterday"}"#).is_none());
    }

    #[test]
    fn age_and_overdue_follow_the_recorded_policy_cap() {
        let record = KeyRotationRecord {
            rotated_at_unix: 1_000,
            policy_max_seconds: Some(500),
            note: None,
        };
        match evaluate_key_age(&record, 1_200, 90) {
            KeyAgeStatus::Measured {
                rotated_at_unix,
                age_seconds,
                policy_max_seconds,
                overdue,
            } => {
                assert_eq!(rotated_at_unix, 1_000);
                assert_eq!(age_seconds, 200);
                assert_eq!(policy_max_seconds, 500);
                assert!(!overdue);
            }
            other => panic!("expected a measurement, got {other:?}"),
        }
        // 超过记录里声明的上限。
        match evaluate_key_age(&record, 1_600, 90) {
            KeyAgeStatus::Measured {
                age_seconds,
                overdue,
                ..
            } => {
                assert_eq!(age_seconds, 600);
                assert!(overdue);
            }
            other => panic!("expected a measurement, got {other:?}"),
        }
        // 记录没写上限：用调用方的声明缺省，判据两侧都有界。
        let bare = KeyRotationRecord {
            rotated_at_unix: 1_000,
            policy_max_seconds: None,
            note: None,
        };
        match evaluate_key_age(&bare, 1_050, 90) {
            KeyAgeStatus::Measured {
                overdue,
                policy_max_seconds,
                ..
            } => {
                assert!(!overdue);
                assert_eq!(policy_max_seconds, 90);
            }
            other => panic!("expected a measurement, got {other:?}"),
        }
    }

    #[test]
    fn a_rotation_timestamp_in_the_future_is_clock_behind_not_zero_age() {
        let record = KeyRotationRecord {
            rotated_at_unix: 2_000,
            policy_max_seconds: None,
            note: None,
        };
        assert_eq!(
            evaluate_key_age(&record, 1_000, 90),
            KeyAgeStatus::Unmeasurable {
                reason: UnmeasurableReason::ClockBehind,
                rotated_at_unix: Some(2_000),
            }
        );
    }

    #[test]
    fn a_missing_broken_or_future_record_file_reads_as_unmeasurable() {
        let dir =
            std::env::temp_dir().join(format!("admitter-key-file-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let missing = dir.join("absent.json");
        assert_eq!(
            read_key_age_status(&missing, 90, 1_000),
            KeyAgeStatus::Unmeasurable {
                reason: UnmeasurableReason::Missing,
                rotated_at_unix: None,
            }
        );

        let broken = dir.join("broken.json");
        std::fs::write(&broken, "{ not json").unwrap();
        assert_eq!(
            read_key_age_status(&broken, 90, 1_000),
            KeyAgeStatus::Unmeasurable {
                reason: UnmeasurableReason::Malformed,
                rotated_at_unix: None,
            }
        );

        let future = dir.join("future.json");
        std::fs::write(&future, r#"{"rotated_at_unix": 2000}"#).unwrap();
        assert_eq!(
            read_key_age_status(&future, 90, 1_000),
            KeyAgeStatus::Unmeasurable {
                reason: UnmeasurableReason::ClockBehind,
                rotated_at_unix: Some(2_000),
            }
        );
    }

    #[test]
    fn a_good_record_file_yields_a_measurement() {
        let dir =
            std::env::temp_dir().join(format!("admitter-key-file-good-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("key-rotation.json");
        std::fs::write(
            &good,
            r#"{"rotated_at_unix": 1000, "policy_max_seconds": 300}"#,
        )
        .unwrap();
        match read_key_age_status(&good, 90, 1_100) {
            KeyAgeStatus::Measured {
                rotated_at_unix,
                age_seconds,
                policy_max_seconds,
                overdue,
            } => {
                assert_eq!(rotated_at_unix, 1_000);
                assert_eq!(age_seconds, 100);
                assert_eq!(policy_max_seconds, 300);
                assert!(!overdue);
            }
            other => panic!("expected a measurement, got {other:?}"),
        }
    }

    #[test]
    fn the_key_age_body_distinguishes_measured_from_unmeasurable() {
        let measured = key_age_body(
            &KeyAgeStatus::Measured {
                rotated_at_unix: 1_700_000_000,
                age_seconds: 42,
                policy_max_seconds: 7_776_000,
                overdue: false,
            },
            7_776_000,
        );
        assert_eq!(measured["present"], true);
        assert_eq!(measured["rotated_at"], "2023-11-14T22:13:20Z");
        assert_eq!(measured["rotated_at_unix"], 1_700_000_000);
        assert_eq!(measured["age_seconds"], 42);
        assert_eq!(measured["policy_max_seconds"], 7_776_000);
        assert_eq!(measured["overdue"], false);

        let unmeasurable = key_age_body(
            &KeyAgeStatus::Unmeasurable {
                reason: UnmeasurableReason::Missing,
                rotated_at_unix: None,
            },
            7_776_000,
        );
        assert_eq!(unmeasurable["present"], false);
        assert_eq!(unmeasurable["reason"], "missing");
        assert_eq!(unmeasurable["policy_max_seconds"], 7_776_000);
        // 量不到时年龄与时刻整体缺席：这里必须是「没有读数」，不是 0。
        assert!(unmeasurable.get("age_seconds").is_none());
        assert!(unmeasurable.get("rotated_at").is_none());
    }

    #[test]
    fn the_metrics_body_keeps_absent_distinct_from_zero() {
        let measured = key_metrics_text(&KeyAgeStatus::Measured {
            rotated_at_unix: 1_700_000_000,
            age_seconds: 42,
            policy_max_seconds: 7_776_000,
            overdue: true,
        });
        assert!(
            measured.contains("cogneva_easytier_key_present 1\n"),
            "{measured}"
        );
        assert!(
            measured.contains("cogneva_easytier_key_age_seconds 42\n"),
            "{measured}"
        );
        assert!(
            measured.contains("cogneva_easytier_key_rotation_timestamp_seconds 1700000000\n"),
            "{measured}"
        );
        assert!(
            measured.contains("cogneva_easytier_key_overdue 1\n"),
            "{measured}"
        );

        let unmeasurable = key_metrics_text(&KeyAgeStatus::Unmeasurable {
            reason: UnmeasurableReason::Malformed,
            rotated_at_unix: None,
        });
        assert!(
            unmeasurable.contains("cogneva_easytier_key_present 0\n"),
            "{unmeasurable}"
        );
        // 量不到时年龄与时点序列整体缺席：「抓不到」不能读成「刚轮换完」。
        assert!(!unmeasurable.contains("cogneva_easytier_key_age_seconds"));
        assert!(!unmeasurable.contains("cogneva_easytier_key_rotation_timestamp_seconds"));
        assert!(!unmeasurable.contains("cogneva_easytier_key_overdue"));
    }

    #[tokio::test]
    async fn the_key_age_and_metrics_endpoints_report_the_rotation_record() {
        let dir =
            std::env::temp_dir().join(format!("admitter-key-http-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rotation_file = dir.join("key-rotation.json");
        // 一份 2023 年的轮换记录：对本机 2026 年的钟必超限，
        // overdue 那一面也顺带被练到。
        std::fs::write(
            &rotation_file,
            r#"{"rotated_at_unix": 1700000000, "policy_max_seconds": 7776000, "note": "drill"}"#,
        )
        .unwrap();
        let (http_addr, _) = spawn(Config {
            server: "https://10.0.0.1:6443".into(),
            token: "K10test".into(),
            k3s_version: Some("v1.36.4+k3s1".to_string()),
            peers_file: dir.join("peers"),
            peers_cmd: "false".into(),
            nodes_cmd: "printf '{\"items\":[]}'".into(),
            key_rotation_file: rotation_file,
            key_max_age_seconds: 7_776_000,
            http_port: 0,
            udp_port: 0,
        })
        .await
        .unwrap();

        let response = reqwest::get(format!("http://{http_addr}/key-age"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["present"], true);
        assert_eq!(body["rotated_at"], "2023-11-14T22:13:20Z");
        assert_eq!(body["rotated_at_unix"], 1_700_000_000);
        assert_eq!(body["policy_max_seconds"], 7_776_000);
        assert_eq!(body["overdue"], true);
        assert!(body["age_seconds"].as_u64().unwrap() > 0);

        let response = reqwest::get(format!("http://{http_addr}/metrics"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.headers()["content-type"],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let text = response.text().await.unwrap();
        assert!(text.contains("cogneva_easytier_key_present 1\n"), "{text}");
        assert!(text.contains("cogneva_easytier_key_age_seconds "), "{text}");
        assert!(
            text.contains("cogneva_easytier_key_rotation_timestamp_seconds 1700000000\n"),
            "{text}"
        );
        assert!(text.contains("cogneva_easytier_key_overdue 1\n"), "{text}");
    }

    #[tokio::test]
    async fn the_key_endpoints_report_unmeasurable_instead_of_zero() {
        let dir =
            std::env::temp_dir().join(format!("admitter-key-http-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (http_addr, _) = spawn(Config {
            server: "https://10.0.0.1:6443".into(),
            token: "K10test".into(),
            k3s_version: Some("v1.36.4+k3s1".to_string()),
            peers_file: dir.join("peers"),
            peers_cmd: "false".into(),
            nodes_cmd: "printf '{\"items\":[]}'".into(),
            key_rotation_file: dir.join("absent.json"),
            key_max_age_seconds: 7_776_000,
            http_port: 0,
            udp_port: 0,
        })
        .await
        .unwrap();

        let response = reqwest::get(format!("http://{http_addr}/key-age"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["present"], false);
        assert_eq!(body["reason"], "missing");
        assert!(body.get("age_seconds").is_none());
        assert!(body.get("rotated_at").is_none());

        let response = reqwest::get(format!("http://{http_addr}/metrics"))
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        let text = response.text().await.unwrap();
        assert!(text.contains("cogneva_easytier_key_present 0\n"), "{text}");
        assert!(!text.contains("cogneva_easytier_key_age_seconds"));
        assert!(!text.contains("cogneva_easytier_key_rotation_timestamp_seconds"));
    }
}
