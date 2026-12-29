//! 零参数发现：一台只有网络身份的机器，自己找到该加入的集群。
//!
//! `join` 原先要人给 `COGNEVA_JOIN_SERVER`。新节点出厂时没有任何集群参数，
//! 所以按固定的阶梯找，前一级不通才走下一级：
//!
//! 1. 显式 `COGNEVA_JOIN_SERVER`（兼容旧调用，优先级最高）；
//! 3. LAN 广播：向本网段问一句，站内成员（admitter）答 server 地址；
//! 4. easytier peer 名单：本机已是 overlay peer，`easytier-cli peer list` 给出
//!    各站主机的短名（`host-a`…），按魔法 DNS 的 search domain 解析成 overlay 地址；
//! 5. easytier 魔法 DNS：`cogneva.internal`（zone 根，只有网络侧给了别名才解析）；
//! 6. rendezvous：`COGNEVA_JOIN_RENDEZVOUS` 指向的 HTTP(S) 地址。
//!
//! 顺序就是网络优先级：物理 LAN 先于跨站隧道，隧道先于公网。peer 名单排在魔法
//! DNS 之前，是因为 zone 根本身不是主机名（2026-12-10 空白机实测不解析），而
//! 短名既解析得开、又正好是服务端证书的 SAN（`host-a` 而不是 FQDN）。
//!
//! 发现只回答「server 在哪」。凭证是下一层：`acquire_token` 先看显式 token、
//! 再看 token 文件，最后向 admitter 的接纳端点要一个短期凭证。

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Result};

use crate::admitter::{NODE_APPEARANCE_ATTEMPTS, NODE_WAIT_INTERVAL};

/// 发现协议在 LAN 内的问答端口。
// cap: fixed — 这是发现协议自己的端口，客户端与 admitter 在同一处声明；不是容量界
// keep: 删掉这个界：两端必须读同一个端口号，写第二份就会一端问、另一端不听
pub const DISCOVERY_PORT: u16 = 47893;

/// admitter 发放一次性凭证的 HTTP 端口。
// cap: fixed — 接纳协议的端口，与 DISCOVERY_PORT 同一类；不是容量界
// keep: 节点与 admitter 必须读同一个数
pub const ADMISSION_PORT: u16 = 47894;

/// easytier 魔法 DNS 里集群的固定名字。
// cap: fixed — 这是 easytier 的命名约定（`accept-dns` 下解析），不是可调容量
// keep: 删掉这个界：改名要同时改网络侧，只改这一处会解析不到集群
pub const MAGIC_DNS_HOST: &str = "cogneva.internal";

/// K3s apiserver 的默认端口。
// cap: fixed — K3s 协议的约定端口；显式 URL 带端口时不用它
// keep: 删掉这个界：K3s 协议的约定端口；显式 URL 带端口时不用它
const K3S_API_PORT: u16 = 6443;

/// 一次 LAN 问答的等待窗口。
///
/// 一帧 UDP 广播在本 LAN 内的往返是毫秒级（同站实测建连约 0.5ms）；窗口取到
/// 秒级是为了容纳首包丢失与一起启动的成员应答，窗口过后就走下一级，不让人等。
// cap: fixed — 发现协议的一问一答窗口；服务端必须在该窗口内作答，客户端只等一个窗口
// keep: 没有窗口就没有「这一级不通」的判据，零参数 join 会挂在第一级
// wall: 等=本网段广播的一句应答 / 等不到=返回 None / 续跑=调用方下一轮发现重发
const LAN_WINDOW: Duration = Duration::from_secs(2);

/// 旧调用给的那一个地址；与别的地址来源并列，优先级最高。
const JOIN_SERVER_ENV: &str = "COGNEVA_JOIN_SERVER";
/// 显式给的那枚 token 的环境变量名。给的时候由它当发现阶梯的第一级，日志里
/// 记的也是这个名字；两处各写一遍，改名时就只剩一处被改。
pub const JOIN_TOKEN_ENV: &str = "COGNEVA_JOIN_TOKEN";

/// 一次 TCP 可达性探测的上限。
// cap: fixed — 与 K3s 安装脚本自己的连接超时同一量级；这里只判「这个候选答不答话」
// keep: 没有上限时，一个黑洞地址会把整条发现链拖住
// wall: 等=对一个候选地址的 TCP 连接 / 等不到=判不可达，试下一个地址 / 续跑=发现循环无状态，下一轮重试
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// rendezvous 一次 HTTP 查询的上限。
// cap: fixed — 跨公网的一次查询，与 PROBE_TIMEOUT 同一量级；失败即走完阶梯
// keep: 公网查询没有上限会让最后一级永远不返回
// wall: 等=rendezvous HTTP 应答 / 等不到=返回 None / 续跑=调用方下一轮重试
const RENDEZVOUS_TIMEOUT: Duration = Duration::from_secs(3);

/// 发现请求的字节。带上版本，答话方可以据此拒绝不认识的格式。
// cap: fixed — 发现协议的报文格式
// keep: 删掉这个界：发现协议的报文格式
pub const DISCOVERY_REQUEST: &[u8] = b"COGNEVA-DISCOVER/1\n";

/// 一个候选 server 是从哪一级找到的。日志与错误信息都要说清楚这一级，
/// 否则「发现失败」看不出是 LAN 没成员还是魔法 DNS 没配。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Explicit,
    LanBroadcast,
    OverlayPeers,
    MagicDns,
    Rendezvous,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => JOIN_SERVER_ENV,
            Self::LanBroadcast => "LAN 广播",
            Self::OverlayPeers => "easytier peer 名单",
            Self::MagicDns => "easytier 魔法 DNS",
            Self::Rendezvous => "rendezvous",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub server: String,
    pub source: Source,
}

/// 把用户给的地址规整成 `https://host:6443`。
///
/// 只补协议与端口，不猜路径：K3s 的 server 地址就是 scheme + host + port，
/// 多一段路径不会被 installer 接受。
pub fn normalize_server(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (scheme, rest) = match raw.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => ("https://".to_string(), raw),
    };
    let rest = rest.trim_end_matches('/');
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    let has_port = if rest.starts_with('[') {
        // IPv6 字面量：[::1] 或 [::1]:6443
        rest.rsplit_once(']')
            .map(|(_, tail)| tail.starts_with(':'))
            .unwrap_or(false)
    } else {
        rest.rsplit_once(':')
            .map(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false)
    };
    Some(if has_port {
        format!("{scheme}{rest}")
    } else {
        format!("{scheme}{rest}:{K3S_API_PORT}")
    })
}

/// 按阶梯生成候选，同级内去重（同一个 server 被两级同时给出时只留先出现的那条）。
pub fn candidates(
    explicit: Option<&str>,
    lan: Option<&str>,
    magic_dns: Option<&str>,
    rendezvous: Option<&str>,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for (raw, source) in [
        (explicit, Source::Explicit),
        (lan, Source::LanBroadcast),
        (magic_dns, Source::MagicDns),
        (rendezvous, Source::Rendezvous),
    ] {
        let Some(server) = raw.and_then(normalize_server) else {
            continue;
        };
        if out.iter().any(|c| c.server == server) {
            continue;
        }
        out.push(Candidate { server, source });
    }
    out
}

/// 解析 LAN 应答。格式是 `{"server":"https://192.0.2.34:6443"}`，
/// 多余字段忽略；没有 server 或地址不合法就当这一包没答。
pub fn parse_lan_response(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value.get("server")?.as_str().and_then(normalize_server)
}

/// 解析 rendezvous 应答，与 LAN 应答同一形状。
pub fn parse_rendezvous_response(bytes: &[u8]) -> Option<String> {
    parse_lan_response(bytes)
}

fn host_port(server: &str) -> Option<(String, u16)> {
    let rest = server.split_once("://").map(|(_, r)| r)?;
    let rest = rest.trim_end_matches('/');
    if let Some(inner) = rest.strip_prefix('[') {
        let (host, tail) = inner.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse().ok()?;
        return Some((host.to_string(), port));
    }
    let (host, port) = rest.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

/// 这个候选答不答话：能建立到 apiserver 端口的 TCP 连接就算答话。
///
/// 不在这里做 TLS/认证：发现阶段节点没有集群凭证，能连上端口就已经把
/// 「地址对不对」问清楚了；凭证由 `acquire_token` 负责。
pub async fn reachable(server: &str) -> bool {
    let Some((host, port)) = host_port(server) else {
        return false;
    };
    let Ok(addr) = tokio::net::lookup_host((host.as_str(), port)).await else {
        return false;
    };
    for addr in addr {
        // wall: 等=对一个候选地址的 TCP 连接 / 等不到=判不可达，试下一个地址 / 续跑=发现循环无状态，下一轮重试
        if tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect(addr))
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// 向本网段广播一句，等一个窗口的应答。
///
/// 只发受限广播（255.255.255.255）：站内成员由 admitter 监听该端口；
/// 不枚举接口，免得为了一个发现包引入网卡枚举依赖。
pub async fn lan_ask() -> Option<String> {
    let sock = tokio::net::UdpSocket::bind("0.0.0.0:0").await.ok()?;
    sock.set_broadcast(true).ok()?;
    sock.send_to(DISCOVERY_REQUEST, ("255.255.255.255", DISCOVERY_PORT))
        .await
        .ok()?;
    let deadline = tokio::time::Instant::now() + LAN_WINDOW;
    let mut buf = [0u8; 512];
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        // wall: 等=本网段广播的一句应答 / 等不到=返回 None / 续跑=调用方下一轮发现重发
        match tokio::time::timeout(left, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _))) => {
                if let Some(server) = parse_lan_response(&buf[..n]) {
                    return Some(server);
                }
            }
            _ => return None,
        }
    }
}

/// One non-local, non-relay peer from this machine's overlay table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayPeer {
    pub host: String,
    pub address: String,
}

/// Parse the local EasyTier peer table into peer host + overlay address.
///
/// The table's first two columns are the overlay address and the hostname:
/// `| 198.51.100.4/24 | host-a | p2p | ...`. Public relays have no overlay
/// address, and the local row names this machine -- neither is a server to
/// join. The names are short (`host-a`, not `host-a.cogneva.internal`) on
/// purpose: that is what the magic DNS search domain resolves and what the
/// serving certificates carry as a SAN.
fn easytier_peers(list_output: &str) -> Vec<OverlayPeer> {
    let mut peers: Vec<OverlayPeer> = Vec::new();
    for line in list_output.lines() {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        if fields.len() < 4 {
            continue;
        }
        let address = fields[1];
        let host = fields[2];
        let cost = fields[3];
        if host.is_empty() || host.starts_with("PublicServer") {
            continue;
        }
        // The overlay's own table decides the range; refusing anything outside
        // 10/8 made a 100.64/10 or an IPv6 overlay invisible to the ladder.
        let Some(ip) = address
            .split('/')
            .next()
            .unwrap_or("")
            .parse::<std::net::IpAddr>()
            .ok()
        else {
            continue;
        };
        // The local row's cost column says "Local"; it is this machine, not a
        // peer.
        if cost == "Local" {
            continue;
        }
        if !peers.iter().any(|known| known.host == host) {
            peers.push(OverlayPeer {
                host: host.to_string(),
                address: ip.to_string(),
            });
        }
    }
    peers
}

/// Every peer hostname the local EasyTier CLI reports, in list order.
fn easytier_peer_hosts(list_output: &str) -> Vec<String> {
    easytier_peers(list_output)
        .into_iter()
        .map(|peer| peer.host)
        .collect()
}

/// Ask the local overlay for every peer on the trusted network. Empty when the
/// CLI is absent, unreadable, or the overlay has no peers. A blank first node
/// on a fresh network sees its own row only, which is filtered out here.
pub async fn overlay_peers() -> Vec<OverlayPeer> {
    let out = tokio::process::Command::new("easytier-cli")
        .args(["peer", "list"])
        .output()
        .await;
    let Ok(out) = out else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    easytier_peers(&String::from_utf8_lossy(&out.stdout))
}

/// Ask the local overlay for its peers. `None` when the CLI is absent or
/// unreadable: a machine that reached the ladder without EasyTier simply has
/// no peers to ask, and the next rung still gets its turn.
async fn peers_ask() -> Option<Vec<String>> {
    let out = tokio::process::Command::new("easytier-cli")
        .args(["peer", "list"])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let hosts = easytier_peer_hosts(&String::from_utf8_lossy(&out.stdout));
    (!hosts.is_empty()).then_some(hosts)
}

/// Whether the local overlay can see at least one peer that is not a public
/// relay and not this machine.
///
/// The onboarding decision needs this when discovery finds no reachable
/// server: a blank first node at a new site has no peers and may greenfield,
/// while a candidate whose overlay is up but whose probe lost the race must
/// keep retrying the idempotent join instead of starting a second control
/// plane. `peers_ask` already applies the relay/self filters; this only names
/// the boolean the caller is allowed to read.
pub async fn overlay_peer_present() -> bool {
    peers_ask().await.is_some()
}

/// 引导期的 HTTP 客户端，全 crate 唯一的构造点。
///
/// 引导器在读到任何部署配置之前就要发请求，`cog_net::build_client` 那份设置
/// 在这里没有输入可读；因此这里自己构造一次，但只构造一次——每个请求各自带
/// 自己的截止期（RENDEZVOUS_TIMEOUT / PROBE_TIMEOUT，placement 那趟按
/// admitter 的节点等待窗口算出来），
/// 连接池与代理的默认值在三个调用点之间不会各长一套。
fn bootstrap_http_client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn rendezvous_ask(url: &str) -> Option<String> {
    let client = bootstrap_http_client();
    let response = client
        .get(url)
        .timeout(RENDEZVOUS_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    parse_rendezvous_response(&bytes)
}

/// 已入群且 agent 活着：join 应该原地跳过。
///
/// 成员身份来自集群自身（node 列表里有这台机器）＋ agent active；不读本机
/// 配置文件。文件是 k3s 的写入端，不是发现或判定的来源。
pub fn join_already_done(agent_active: bool, node_in_cluster: bool) -> bool {
    agent_active && node_in_cluster
}

/// 无参数启动时该装新集群还是加入已发现的集群。
///
/// 本机已经是 server 就装（或复用）本机集群；否则只要发现了可达的 server，
/// 就以 agent 加入——空白机不许在看得见集群时再造第二个控制面。
pub fn should_join(local_server_active: bool, discovered: bool) -> bool {
    !local_server_active && discovered
}

/// 空白机恢复必须落到自己的新集群，不能被同网段里恰好可见的现网集群带走。
/// 该开关只认显式的 `1`，由需要独立安装的调用方设置；默认的零参数入群行为不变。
pub const STANDALONE_ENV: &str = "COGNEVA_BOOTSTRAP_STANDALONE";

pub fn standalone_requested_from(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("1"))
}

pub fn standalone_requested() -> bool {
    standalone_requested_from(std::env::var(STANDALONE_ENV).ok().as_deref())
}

/// 走完整条阶梯，返回第一个可达的候选。
///
/// LAN 与魔法 DNS 只在没有更高优先级候选时才问：显式地址或已有配置已经
/// 足够时，不发多余的网络请求。
pub async fn discover_server() -> Result<Candidate> {
    let explicit = std::env::var(JOIN_SERVER_ENV).ok();
    let mut tried: Vec<String> = Vec::new();

    for (raw, source) in [(explicit.as_deref(), Source::Explicit)] {
        let Some(server) = raw.and_then(normalize_server) else {
            continue;
        };
        tried.push(format!("{}: {server}", source.as_str()));
        if reachable(&server).await {
            return Ok(Candidate { server, source });
        }
    }

    if let Some(server) = lan_ask().await {
        tried.push(format!("{}: {server}", Source::LanBroadcast.as_str()));
        if reachable(&server).await {
            return Ok(Candidate {
                server,
                source: Source::LanBroadcast,
            });
        }
    }

    if let Some(hosts) = peers_ask().await {
        for host in hosts {
            let Some(server) = normalize_server(&host) else {
                continue;
            };
            tried.push(format!("{}: {server}", Source::OverlayPeers.as_str()));
            if reachable(&server).await {
                return Ok(Candidate {
                    server,
                    source: Source::OverlayPeers,
                });
            }
        }
    }

    if let Some(server) = normalize_server(MAGIC_DNS_HOST) {
        tried.push(format!("{}: {server}", Source::MagicDns.as_str()));
        if reachable(&server).await {
            return Ok(Candidate {
                server,
                source: Source::MagicDns,
            });
        }
    }

    if let Ok(url) = std::env::var("COGNEVA_JOIN_RENDEZVOUS") {
        if let Some(server) = rendezvous_ask(&url).await {
            tried.push(format!("{}: {server}", Source::Rendezvous.as_str()));
            if reachable(&server).await {
                return Ok(Candidate {
                    server,
                    source: Source::Rendezvous,
                });
            }
        }
    }

    let detail = if tried.is_empty() {
        "没有任何一级给出候选".to_string()
    } else {
        format!("试过 {}", tried.join("；"))
    };
    bail!(
        "没有发现可加入的集群（{detail}）。本机需要在物理 LAN 内、或已加入 easytier \
         虚拟网（魔法 DNS 可解析 {MAGIC_DNS_HOST}）；也可以用 COGNEVA_JOIN_SERVER 显式指定"
    )
}

/// 本机在可信网络里的稳定身份。
///
/// 优先显式 `COGNEVA_PEER_ID`；否则用 hostname。**不用 IP**：DHCP 会漂，
/// 而 peer 清单与 node 对象在 hostname 上相遇。
pub fn local_peer_id() -> Option<String> {
    std::env::var("COGNEVA_PEER_ID")
        .ok()
        .filter(|id| !id.trim().is_empty())
        .or_else(overlay_hostname)
        .or_else(|| {
            std::fs::read_to_string("/proc/sys/kernel/hostname")
                .ok()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
        })
}

/// This machine's name in the overlay, which is the identity the peer table and
/// the admitter use.
///
/// The kernel hostname is not a substitute: cloud images name the VM
/// (`cloud-vm`), while the peer joined the network as `worker-b`. Keying
/// trust on the kernel name makes every such machine a stranger to the
/// admitter, and the fix must not be a per-machine environment variable --
/// that is the parameter the zero-parameter join exists to remove.
fn overlay_hostname() -> Option<String> {
    local_hostname_from_peer_list(&easytier_peer_table()?)
}

/// The device and address this machine's overlay identity lives on.
///
/// A blank machine's first interface is the cloud NIC, and letting K3s pick it
/// registers the node -- and its pod subnet -- on a network the cluster cannot
/// reach. The overlay's own table names the address; `ip` names the device
/// that carries it. Both are read, neither is configured.
pub fn overlay_identity() -> Option<(String, String)> {
    let address = local_address_from_peer_list(&easytier_peer_table()?)?;
    let out = std::process::Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if !line.contains(&format!("inet {address}/")) {
            continue;
        }
        // "2: tun0    inet 198.51.100.5/24 scope global tun0\..."
        let device = line.split_whitespace().nth(1)?.trim_end_matches(':');
        if !device.is_empty() {
            return Some((device.to_string(), address));
        }
    }
    None
}

fn easytier_peer_table() -> Option<String> {
    let out = std::process::Command::new("easytier-cli")
        .args(["peer", "list"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The site label and the two annotations this machine would carry, derived
/// from its own overlay address and interface table.
pub fn local_placement() -> Option<(String, String, String)> {
    let (_, address) = overlay_identity()?;
    let out = std::process::Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let interfaces = crate::parse_ipv4_interfaces(&String::from_utf8_lossy(&out.stdout));
    crate::node_placement_annotations(&interfaces, &address, false)
}

/// Report this machine's placement to the admitter, which writes the node
/// labels and annotations a kubelet has no rights to write itself.
///
/// The report goes to the discovered server first and then to the other overlay
/// peers: the admitter lives on one of them, not necessarily the one discovery
/// picked. Best-effort -- the join has already succeeded either way.
pub async fn record_placement(
    server: &str,
    site: &str,
    physical: &str,
    iface: &str,
    subnet: &str,
) -> bool {
    let Some(peer) = local_peer_id() else {
        return false;
    };
    // Plain query values: every field is a hostname, a site word, an interface
    // name or a CIDR, and the admitter validates each against its own charset.
    // Percent-encoding the CIDR's `/` produced `%2F`, which the admitter does
    // not decode -- a placement that never landed and a node with no site.
    // `site` is the role (worker/server); `physical` is the label value that
    // names this site. Both are needed: the first places request-face workloads
    // by role, the second selects the site's registry cache. The caller reads
    // an existing label before falling back to the peer name, so a repeat join
    // cannot turn the built-in `worker` site into a second `cogneva` site.
    let query =
        format!("peer={peer}&site={site}&physical={physical}&iface={iface}&subnet={subnet}");
    let mut hosts = Vec::new();
    if let Some((host, _)) = host_port(server) {
        hosts.push(host);
    }
    if let Some(peers) = peers_ask().await {
        hosts.extend(peers);
    }
    let client = bootstrap_http_client();
    for host in hosts {
        let url = format!("http://{host}:{ADMISSION_PORT}/record-placement?{query}");
        let Ok(response) = client
            .get(&url)
            // The wait follows the protocol, not a chosen number: the admitter
            // tries to write the placement for its own node-appearance window,
            // and the reply can only arrive after that plus one round trip.
            // A shorter deadline would read "the node has not registered yet"
            // as "the placement was not written".
            .timeout(NODE_WAIT_INTERVAL * NODE_APPEARANCE_ATTEMPTS + RENDEZVOUS_TIMEOUT)
            .send()
            .await
        else {
            continue;
        };
        if response.status().is_success() {
            return true;
        }
    }
    false
}

/// Ask the admitter for this site's registry cache endpoint.
///
/// The answer is an address (`http://127.0.0.1:<NodePort>`), not a credential.
/// It is read from the same endpoint ConfigMap the cache controller maintains;
/// a cache that appears after the join is therefore picked up by the next
/// repeat bootstrap rather than requiring an operator to edit registries.yaml.
pub async fn registry_endpoint(server: &str, site: &str) -> Option<(String, String)> {
    if site.is_empty() {
        return None;
    }
    let mut hosts = Vec::new();
    if let Some((host, _)) = host_port(server) {
        hosts.push(host);
    }
    if let Some(peers) = peers_ask().await {
        hosts.extend(peers);
    }
    let client = bootstrap_http_client();
    for host in hosts {
        let url = format!("http://{host}:{ADMISSION_PORT}/registry-endpoint?site={site}");
        let Ok(response) = client.get(&url).timeout(RENDEZVOUS_TIMEOUT).send().await else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(body) = response.json::<serde_json::Value>().await else {
            continue;
        };
        let (Some(host), Some(endpoint)) = (
            body.get("host")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty()),
            body.get("endpoint")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty()),
        ) else {
            continue;
        };
        return Some((host.to_string(), endpoint.to_string()));
    }
    None
}

/// The label value the cache controller places by. Servers share the writer
/// site; each worker uses its own overlay name. Labelling a server with its
/// hostname would make the controller build a cache for every control-plane
/// machine even though the writer is already there.
pub fn physical_site(role: &str, peer: &str) -> String {
    if role == "server" {
        "server".to_string()
    } else {
        peer.to_string()
    }
}

#[cfg(test)]
mod physical_site_tests {
    use super::physical_site;

    #[test]
    fn servers_share_the_writer_site_and_workers_keep_their_peer_name() {
        assert_eq!(physical_site("server", "server-node"), "server");
        assert_eq!(physical_site("worker", "worker-node"), "worker-node");
    }
}

/// The address on the peer table's `Local` row, without its prefix length.
fn local_address_from_peer_list(list_output: &str) -> Option<String> {
    for line in list_output.lines() {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        if fields.len() < 4 || fields[3] != "Local" {
            continue;
        }
        let address = fields[1].split('/').next().unwrap_or_default();
        if !address.is_empty() {
            return Some(address.to_string());
        }
    }
    None
}

/// The hostname on the peer table's `Local` row.
fn local_hostname_from_peer_list(list_output: &str) -> Option<String> {
    for line in list_output.lines() {
        let fields: Vec<&str> = line.split('|').map(str::trim).collect();
        if fields.len() < 4 || fields[3] != "Local" {
            continue;
        }
        let host = fields[2];
        if !host.is_empty() {
            return Some(host.to_string());
        }
    }
    None
}

/// 把 peer 身份放进接纳请求。身份是查询参数而不是来源地址：peer 清单里
/// 记的是稳定身份，节点从 LAN 直连 admitter 时来源地址并不在清单里。
pub fn with_peer_query(url: &str, peer: Option<&str>) -> String {
    let Some(peer) = peer.filter(|p| !p.is_empty()) else {
        return url.to_string();
    };
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}peer={}", percent_encode(peer))
}

fn percent_encode(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 凭证从哪来，按顺序尝试。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    Explicit(String),
    File(PathBuf),
    Admission(String),
}

/// 生成凭证来源计划。显式 token 与文件是旧调用方式；两者都没有时，最后一级
/// 是 admitter 的接纳端点——地址可显式给，也可从已发现的 server 推导。
pub fn token_plan(
    explicit: Option<String>,
    file: Option<PathBuf>,
    server: &str,
    admission_url: Option<String>,
) -> Vec<TokenSource> {
    let mut out = Vec::new();
    if let Some(token) = explicit.filter(|t| !t.trim().is_empty()) {
        out.push(TokenSource::Explicit(token.trim().to_string()));
    }
    if let Some(path) = file {
        out.push(TokenSource::File(path));
    }
    if let Some(url) = admission_url.filter(|u| !u.trim().is_empty()) {
        out.push(TokenSource::Admission(url));
    } else if let Some((host, _)) = host_port(server) {
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        out.push(TokenSource::Admission(format!(
            "http://{host}:{ADMISSION_PORT}/join-token"
        )));
    }
    out
}

/// A join credential, and the k3s version the cluster runs when the admitter
/// named one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    pub token: String,
    /// The version the joining agent must install. The apiserver's `/version`
    /// is not anonymous, so a blank machine cannot read it; the admitter runs
    /// on a server and can.
    pub k3s_version: Option<String>,
    /// Which rung supplied the token (explicit env, token file, or admitter
    /// URL). The join logs this so a blank-machine log names the credential
    /// path; the token itself is never logged.
    pub source: String,
}

fn parse_token_response(bytes: &[u8]) -> Option<Admission> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let token = value.get("token")?.as_str()?.trim().to_string();
    if token.is_empty() {
        return None;
    }
    let k3s_version = value
        .get("k3s_version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    Some(Admission {
        token,
        k3s_version,
        source: String::new(),
    })
}

async fn admission_token(url: &str) -> Option<Admission> {
    let client = bootstrap_http_client();
    let response = client.get(url).timeout(PROBE_TIMEOUT).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    parse_token_response(&bytes).map(|mut admission| {
        admission.source = format!("admitter {url}");
        admission
    })
}

/// 按 `token_plan` 的顺序取第一个能用的凭证。
///
/// 文件不存在不是错误——那只是这一级没给；最后一级（接纳端点）也不通时，
/// 错误信息把试过的每一级都列出来，人一眼能看出是没 token 还是 admitter 没起。
pub async fn acquire_token(server: &str) -> Result<Admission> {
    let explicit = std::env::var(JOIN_TOKEN_ENV).ok();
    let file = std::env::var("COGNEVA_JOIN_TOKEN_FILE")
        .ok()
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from("/var/lib/rancher/k3s/server/node-token")));
    let admission_url = std::env::var("COGNEVA_JOIN_TOKEN_URL").ok();

    let plan = token_plan(explicit, file, server, admission_url);
    let mut tried = Vec::new();
    for source in plan {
        match source {
            TokenSource::Explicit(token) => {
                return Ok(Admission {
                    token,
                    k3s_version: None,
                    source: JOIN_TOKEN_ENV.to_string(),
                })
            }
            TokenSource::File(path) => {
                tried.push(format!("文件 {}", path.display()));
                if let Ok(token) = std::fs::read_to_string(&path) {
                    let token = token.trim();
                    if !token.is_empty() {
                        return Ok(Admission {
                            token: token.to_string(),
                            k3s_version: None,
                            source: format!("token file {}", path.display()),
                        });
                    }
                }
            }
            TokenSource::Admission(url) => {
                let url = with_peer_query(&url, local_peer_id().as_deref());
                tried.push(format!("接纳端点 {url}"));
                if let Some(admission) = admission_token(&url).await {
                    return Ok(admission);
                }
                // The admitter runs on one server of the site, and discovery may
                // have picked a different one (the first reachable peer). The
                // token is cluster-wide, so ask the other overlay peers before
                // giving up: a blank machine has no file to fall back to.
                if let Some(hosts) = peers_ask().await {
                    for host in hosts {
                        let fallback = with_peer_query(
                            &format!("http://{host}:{ADMISSION_PORT}/join-token"),
                            local_peer_id().as_deref(),
                        );
                        if fallback == url {
                            continue;
                        }
                        tried.push(format!("接纳端点 {fallback}"));
                        if let Some(admission) = admission_token(&fallback).await {
                            return Ok(admission);
                        }
                    }
                }
            }
        }
    }
    bail!(
        "没有拿到加入凭证（试过 {}）。检查：token 文件是否存在、admitter 是否已在本站运行；\
         也可以显式给 COGNEVA_JOIN_TOKEN 或 COGNEVA_JOIN_TOKEN_URL",
        tried.join("；")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_agent_on_the_same_server_is_left_alone() {
        assert!(join_already_done(true, true));
        // The agent runs but the cluster does not list this machine: join.
        assert!(!join_already_done(true, false));
        // The machine is a node but its agent is stopped: join has work to do.
        assert!(!join_already_done(false, true));
    }

    #[test]
    fn a_machine_that_can_see_a_cluster_joins_instead_of_building_one() {
        assert!(should_join(false, true));
        // 本机已经是 server：装（或复用）本机的集群，不把自己当 agent 加进去。
        assert!(!should_join(true, true));
        // 什么都没发现：绿地安装。
        assert!(!should_join(false, false));
    }

    #[test]
    fn standalone_must_be_requested_explicitly() {
        assert!(standalone_requested_from(Some("1")));
        assert!(standalone_requested_from(Some(" 1 ")));
        assert!(!standalone_requested_from(Some("0")));
        assert!(!standalone_requested_from(Some("true")));
        assert!(!standalone_requested_from(None));
    }

    #[test]
    fn a_bare_address_gets_the_k3s_scheme_and_port() {
        assert_eq!(
            normalize_server("198.51.100.2"),
            Some("https://198.51.100.2:6443".into())
        );
        assert_eq!(
            normalize_server("https://198.51.100.2:6443/"),
            Some("https://198.51.100.2:6443".into())
        );
        assert_eq!(
            normalize_server("[fd00::1]:6443"),
            Some("https://[fd00::1]:6443".into())
        );
        assert_eq!(normalize_server("  "), None);
        assert_eq!(normalize_server("https://host/path"), None);
    }

    #[test]
    fn the_ladder_keeps_priority_order_and_drops_duplicates() {
        let got = candidates(
            Some("https://a:6443"),
            Some("https://b:6443"),
            Some(MAGIC_DNS_HOST),
            Some("https://c:6443"),
        );
        let order: Vec<_> = got.iter().map(|c| c.server.as_str()).collect();
        assert_eq!(
            order,
            vec![
                "https://a:6443",
                "https://b:6443",
                "https://cogneva.internal:6443",
                "https://c:6443",
            ]
        );
        assert_eq!(got[0].source, Source::Explicit);
        assert_eq!(got[1].source, Source::LanBroadcast);
        assert_eq!(got[2].source, Source::MagicDns);
        assert_eq!(got[3].source, Source::Rendezvous);
    }

    #[test]
    fn an_empty_source_is_skipped_not_rendered_as_a_server() {
        let got = candidates(None, Some(""), None, None);
        assert!(got.is_empty());
    }

    #[test]
    fn a_lan_reply_has_to_carry_a_usable_server() {
        assert_eq!(
            parse_lan_response(br#"{"server":"192.0.2.34:6443"}"#),
            Some("https://192.0.2.34:6443".into())
        );
        assert_eq!(parse_lan_response(br#"{"server":""}"#), None);
        assert_eq!(parse_lan_response(br#"{"other":"x"}"#), None);
        assert_eq!(parse_lan_response(b"not json"), None);
    }

    #[test]
    fn token_sources_are_tried_in_the_order_that_avoids_the_network() {
        let plan = token_plan(
            Some("  explicit  ".into()),
            Some(PathBuf::from("/tmp/token")),
            "https://10.0.0.1:6443",
            None,
        );
        assert_eq!(
            plan,
            vec![
                TokenSource::Explicit("explicit".into()),
                TokenSource::File(PathBuf::from("/tmp/token")),
                TokenSource::Admission("http://10.0.0.1:47894/join-token".into()),
            ]
        );
        // 没有显式地址与文件时，接纳端点仍然在计划里——零参数 join 靠它。
        let plan = token_plan(None, None, "https://10.0.0.1:6443", None);
        assert_eq!(
            plan,
            vec![TokenSource::Admission(
                "http://10.0.0.1:47894/join-token".into()
            )]
        );
    }

    #[test]
    fn an_explicit_admission_url_wins_over_the_derived_one() {
        let plan = token_plan(
            None,
            None,
            "https://10.0.0.1:6443",
            Some("https://admit.example/join-token".into()),
        );
        assert_eq!(
            plan,
            vec![TokenSource::Admission(
                "https://admit.example/join-token".into()
            )]
        );
    }

    #[test]
    fn the_peer_identity_travels_in_the_query_not_in_the_address() {
        assert_eq!(
            with_peer_query("http://10.0.0.1:47894/join-token", Some("peer-x")),
            "http://10.0.0.1:47894/join-token?peer=peer-x"
        );
        assert_eq!(
            with_peer_query("http://x/join-token?a=1", Some("n o")),
            "http://x/join-token?a=1&peer=n%20o"
        );
        assert_eq!(with_peer_query("http://x/j", None), "http://x/j");
    }

    #[test]
    fn a_token_reply_is_only_a_token() {
        let admission = parse_token_response(br#"{"token":"K10abc::server:def"}"#).unwrap();
        assert_eq!(admission.token, "K10abc::server:def");
        // The rung that asked knows its own name; the parser must not invent
        // one, or a log would name a source that did not answer.
        assert!(admission.source.is_empty());
        assert!(parse_token_response(br#"{"token":"  "}"#).is_none());
        assert!(parse_token_response(br#"{"token_file":"/x"}"#).is_none());
    }

    /// The version the joining agent must install travels with the token; a
    /// reply that names no version leaves it unset rather than empty.
    #[test]
    fn the_token_reply_can_name_the_versions_to_install() {
        let admission =
            parse_token_response(br#"{"token":"K10","k3s_version":"v1.36.4+k3s1"}"#).unwrap();
        assert_eq!(admission.token, "K10");
        assert_eq!(admission.k3s_version.as_deref(), Some("v1.36.4+k3s1"));
        let bare = parse_token_response(br#"{"token":"K10"}"#).unwrap();
        assert!(bare.k3s_version.is_none());
        let blank = parse_token_response(br#"{"token":"K10","k3s_version":"  "}"#).unwrap();
        assert!(blank.k3s_version.is_none());
    }

    /// The peer list is the overlay's own answer to "who else is here": the
    /// relay rows carry no overlay address and the local row says Local, so
    /// neither may be treated as a server to join. Duplicates are folded
    /// because the list is a snapshot, not a set.
    #[test]
    fn the_peer_list_names_servers_and_skips_relays_and_self() {
        let table = "\
| ipv4            | hostname                  | cost  | lat(ms) | loss |
|-----------------|---------------------------|-------|---------|------|
| 198.51.100.5/24 | worker-b                     | Local | -       | -    |
|                 | PublicServer_relay | p2p   | 8.93    | 0.0% |
| 198.51.100.2/24 | host-c                     | p2p   | 13.17   | 0.0% |
| 198.51.100.4/24 | host-a                     | p2p   | 13.62   | 0.0% |
| 198.51.100.4/24 | host-a                     | p2p   | 13.62   | 0.0% |
";
        assert_eq!(easytier_peer_hosts(table), vec!["host-c", "host-a"]);
        assert!(easytier_peer_hosts("").is_empty());
    }

    /// The peer table is the overlay's own answer, and every row is judged by
    /// what it says, not by a fixed address range: a 100.64/10 or an IPv6
    /// overlay is a peer like any other, a relay that somehow carries an
    /// address is still not a server to join, and a row without a usable
    /// address is not a host name either.
    #[test]
    fn overlay_peers_carry_the_address_used_for_worker_discovery() {
        let table = "\
| ipv4             | hostname | cost  | lat(ms) | loss |
|------------------|----------|-------|---------|------|
| 198.51.100.5/24  | worker-a | Local | -       | -    |
| 198.51.100.6/24  | worker-b | p2p   | 8.0     | 0.0% |
|                  | PublicServer_relay | p2p | 8.0 | 0.0% |
";
        assert_eq!(
            easytier_peers(table),
            vec![OverlayPeer {
                host: "worker-b".to_string(),
                address: "198.51.100.6".to_string()
            }]
        );
    }

    #[test]
    fn the_peer_table_admits_every_overlay_range_and_nothing_else() {
        let table = "\
| ipv4            | hostname                  | cost  | lat(ms) | loss |
|-----------------|---------------------------|-------|---------|------|
| 100.64.0.9/10   | host-cgn                   | p2p   | 9.10    | 0.0% |
| fd00::9/64      | host-v6                    | p2p   | 9.20    | 0.0% |
| 198.51.100.20/24| PublicServer_with_addr    | p2p   | 9.30    | 0.0% |
| not-an-address  | host-dead                  | p2p   | 9.40    | 0.0% |
| 198.51.100.30/24| host-cgn                   | p2p   | 9.50    | 0.0% |
";
        assert_eq!(easytier_peer_hosts(table), vec!["host-cgn", "host-v6"]);
    }

    /// The overlay's name for this machine is on the row whose cost column says
    /// Local; the kernel hostname can be a different string entirely.
    #[test]
    fn the_local_row_names_this_machine_in_the_overlay() {
        let table = "\
| ipv4            | hostname | cost  | lat(ms) |
|-----------------|----------|-------|---------|
| 198.51.100.5/24 | worker-b    | Local | -       |
| 198.51.100.4/24 | host-a    | p2p   | 13.62   |
";
        assert_eq!(
            local_hostname_from_peer_list(table),
            Some("worker-b".to_string())
        );
        assert_eq!(local_hostname_from_peer_list(""), None);
    }

    /// The address on the same row is the machine's overlay address, without
    /// the prefix length `ip` would need.
    #[test]
    fn the_local_row_carries_the_overlay_address() {
        let table = "\
| ipv4            | hostname | cost  | lat(ms) |
|-----------------|----------|-------|---------|
| 198.51.100.5/24 | worker-b    | Local | -       |
| 198.51.100.4/24 | host-a    | p2p   | 13.62   |
";
        assert_eq!(
            local_address_from_peer_list(table),
            Some("198.51.100.5".to_string())
        );
        assert_eq!(local_address_from_peer_list(""), None);
    }
}
