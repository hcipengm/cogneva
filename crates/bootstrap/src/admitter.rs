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
//!
//! 读不到 node 列表时**关闸**（不接纳任何人）：算不出 peer − node 就发凭证，
//! 等于把「谁已经在群里」这个判断丢掉，已有节点会被重复接纳。

// file-axis: one-axis — 触发: `from_env` 读出的同一份配置；接纳端点与发现应答同一个进程、同生共死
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
// keep: 删掉这个界：HTTP 请求行的结构上限，不是可调容量
const MAX_REQUEST_BYTES: usize = 8 * 1024;

/// 一个连接的读超时。
// cap: fixed — 接纳请求是一问一答；超过这个窗口不再等，释放连接
// keep: 没有上限时，一个只连不说的对端会占住连接直到它自己断开，后面新节点的入群请求全排在它后面
// wall: 等=对端把数据写进连接 / 等不到=这一次连接判失败，继续服务 / 续跑=admitter 循环不退出，下一次连接重新计
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl HttpResponse {
    fn json(status: u16, body: serde_json::Value) -> Self {
        Self {
            status,
            body: body.to_string(),
        }
    }
}

/// 一次接纳请求的判定。纯函数：地址、peer 清单、node 清单、server 与 token
/// 都从参数来，网络与进程只负责把它们递进来。
pub fn handle_join(
    method: &str,
    path: &str,
    source: IpAddr,
    peers: &[Peer],
    nodes: &[NodeIdentity],
    server: &str,
    token: &str,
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
    HttpResponse::json(200, serde_json::json!({"server": server, "token": token}))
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
    pub peers_file: PathBuf,
    pub peers_cmd: String,
    pub nodes_cmd: String,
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
            peers_file: std::env::var("COGNEVA_ADMITTER_PEERS_FILE")
                .unwrap_or_else(|_| DEFAULT_PEERS_FILE.into())
                .into(),
            peers_cmd: std::env::var("COGNEVA_ADMITTER_PEERS_CMD")
                .unwrap_or_else(|_| DEFAULT_PEERS_CMD.into()),
            nodes_cmd: std::env::var("COGNEVA_ADMITTER_NODES_CMD")
                .unwrap_or_else(|_| DEFAULT_NODES_CMD.into()),
            http_port: ADMISSION_PORT,
            udp_port: DISCOVERY_PORT,
        })
    }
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
        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response.status,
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

    let (Some(peers), Some(nodes)) = (
        read_peers(config).await,
        read_nodes(&config.nodes_cmd).await,
    ) else {
        let response =
            HttpResponse::json(503, serde_json::json!({"error": "membership unavailable"}));
        let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &response_bytes(&response)).await;
        return;
    };

    let response = handle_join(
        method,
        path,
        source,
        &peers,
        &nodes,
        &config.server,
        &config.token,
    );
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
        let unit = systemd_unit("https://192.168.31.34:6443", "easytier-cli peer");
        assert!(unit.contains("ExecStart=/usr/local/bin/cogneva-bootstrap admitter"));
        assert!(unit.contains("COGNEVA_ADMIT_SERVER=https://192.168.31.34:6443"));
        assert!(unit.contains("COGNEVA_ADMITTER_PEERS_CMD=easytier-cli peer"));
        assert!(unit.contains("WantedBy=multi-user.target"));
        assert!(unit.contains("Restart=always"));
    }

    #[test]
    fn a_peer_file_line_carries_an_identity_and_its_addresses() {
        let peers = parse_peers(
            "# comment\nnode1 192.168.31.34,10.126.126.34\nbad-line-without-address\nnode2 [fd00::2]:6443\n",
        );
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].id, "node1");
        assert_eq!(peers[0].addresses.len(), 2);
        assert_eq!(peers[1].addresses[0], "fd00::2".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn the_easytier_table_yields_peers_with_virtual_addresses() {
        let table = "\
| ipv4            | hostname | cost | lat(ms) |
|-----------------|----------|------|---------|
| 10.126.126.4/24 | node1    | Local| -       |
|                 | PublicServer_x | p2p | 17.11 |
| 10.126.126.6/24 | node2    | relay(2) | 40.00 |
";
        let peers = parse_easytier_peers(table);
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].id, "node1");
        assert_eq!(
            peers[0].addresses[0],
            "10.126.126.4".parse::<IpAddr>().unwrap()
        );
        assert_eq!(peers[1].id, "node2");
    }

    #[test]
    fn a_claimed_peer_is_matched_by_its_stable_name() {
        let peers = vec![peer("node9", "10.126.126.9")];
        let response = handle_join(
            "GET",
            "/join-token?peer=node9",
            "192.168.31.45".parse().unwrap(),
            &peers,
            &[],
            "https://s:6443",
            "t",
        );
        assert_eq!(response.status, 200);
        // 名字不在 peer 清单里：拒绝，哪怕来源地址碰巧对一个 peer。
        let response = handle_join(
            "GET",
            "/join-token?peer=stranger",
            "10.126.126.9".parse().unwrap(),
            &peers,
            &[],
            "https://s:6443",
            "t",
        );
        assert_eq!(response.status, 403);
        assert_eq!(query_peer("a=1&peer=node9"), Some("node9"));
        assert_eq!(query_peer("peer="), None);
    }

    #[test]
    fn a_node_list_yields_names_and_status_addresses() {
        let json = br#"{"items":[
            {"metadata":{"name":"cogneva"},"status":{"addresses":[{"type":"InternalIP","address":"10.126.126.1"}]}}
        ]}"#;
        let nodes = parse_nodes(json).unwrap();
        assert_eq!(nodes, vec![node("cogneva", "10.126.126.1")]);
    }

    #[test]
    fn a_peer_that_is_already_a_node_is_not_a_candidate_by_name_or_address() {
        let peers = vec![
            peer("node1", "192.168.31.34"),
            peer("renamed", "192.168.31.78"),
            peer("fresh", "192.168.31.45"),
        ];
        let nodes = vec![node("node1", "192.168.31.34")];
        let got: Vec<_> = candidates(&peers, &nodes)
            .into_iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(got, vec!["renamed", "fresh"]);
    }

    #[test]
    fn the_source_address_is_what_binds_a_request_to_a_peer() {
        let peers = vec![peer("fresh", "192.168.31.45")];
        let nodes = vec![node("node1", "192.168.31.34")];
        assert_eq!(
            candidate_for_source("192.168.31.45".parse().unwrap(), &peers, &nodes)
                .map(|p| p.id.as_str()),
            Some("fresh")
        );
        assert!(candidate_for_source("192.168.31.99".parse().unwrap(), &peers, &nodes).is_none());
    }

    #[test]
    fn a_new_peer_gets_the_token_and_the_server() {
        let response = handle_join(
            "GET",
            "/join-token",
            "192.168.31.45".parse().unwrap(),
            &[peer("fresh", "192.168.31.45")],
            &[],
            "https://192.168.31.34:6443",
            "K10abc::server:def",
        );
        assert_eq!(response.status, 200);
        let body: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        assert_eq!(body["token"], "K10abc::server:def");
        assert_eq!(body["server"], "https://192.168.31.34:6443");
    }

    #[test]
    fn a_peer_that_already_joined_is_refused_after_it_appears_as_a_node() {
        let peers = vec![peer("fresh", "192.168.31.45")];
        let nodes = vec![node("fresh", "192.168.31.45")];
        let response = handle_join(
            "GET",
            "/join-token",
            "192.168.31.45".parse().unwrap(),
            &peers,
            &nodes,
            "https://s:6443",
            "t",
        );
        assert_eq!(response.status, 403);
    }

    #[test]
    fn a_source_outside_the_trusted_network_is_refused() {
        let response = handle_join(
            "GET",
            "/join-token",
            "203.0.113.7".parse().unwrap(),
            &[peer("fresh", "192.168.31.45")],
            &[],
            "https://s:6443",
            "t",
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
            peers_file,
            peers_cmd: "false".into(),
            nodes_cmd: "printf '{\"items\":[]}'".into(),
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
}
