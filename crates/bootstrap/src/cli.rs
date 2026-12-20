//! Command-line parsing for the `cogneva-bootstrap` launcher.
//!
//! The rule this module exists to enforce: **an argument the launcher does not
//! understand stops it with a usage message.** Everything the installer can be
//! told lives in the environment (see [`USAGE`]), so no argument has a meaning
//! that could justify "ignore it and install anyway". Before this module every
//! argument was dropped on the floor and the install ran with defaults, which
//! is the worst possible answer: a caller who wrote `--cn-mirror` or `--home
//! /opt/x` got a *successful* install built on settings that were never read,
//! and nothing in the output said so. The launcher mutates the host — it
//! installs a cluster, writes `/var/lib/cogneva-data` and installs host tools —
//! so "it started and finished" is not evidence that it did what was asked.

/// What the launcher was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// No arguments: run the install.
    Run,
    /// Rewrite the host's writeback watermarks from the reading in the
    /// `COGNEVA_NODE_IO_*` variables, installing nothing.
    ///
    /// The install path writes the same drop-in, but only from inside the
    /// K3s-install branch, which returns early once a cluster is up. On a host
    /// that already has one, that condition is false forever: the derivation is
    /// in the tree and the file is never on the disk, and both look like "done".
    /// This subcommand is the same derivation and the same write, reachable
    /// without the install.
    NodeIo,
    /// Apply the rendered ResourceQuota/LimitRange to the cluster, installing
    /// nothing else.
    ///
    /// The rollout loop delivers these kinds like any other manifest (the
    /// ceiling travels with the revision that declares workloads under it), so
    /// this is not their only carrier -- it is the one that works when no
    /// rollout is running: a host between installs, or a ceiling raised in the
    /// tree that someone wants in the cluster without waiting for a delivery.
    /// It takes the number from the rendered artifacts rather than from any
    /// environment variable, so what lands is the tree's own copy.
    Governance,
    /// Join an existing K3s server as an agent, installing nothing else.
    ///
    /// The node runs this itself (cloud-init or first boot), so the server
    /// needs no SSH path to it and the node needs no cluster credentials:
    /// the server is discovered through the fixed ladder and the token comes
    /// from a token file or the admittter endpoint behind that server.
    /// `COGNEVA_NODE_IP` still carries the network
    /// this node was declared with.
    Join,
    /// Install or refresh the node-side unit that runs [`Command::Join`] when
    /// the host boots.
    ///
    /// A one-shot join is enough only when cloud-init happens to run it after
    /// the overlay is up. On a host whose first boot is already over -- or
    /// whose overlay starts later -- the peer remains a candidate forever
    /// because nothing invokes the command again. This installs the missing
    /// trigger; the join itself is still the same idempotent path.
    JoinAgentInstall,
    /// Install or refresh the admission unit on a server node, without a full
    /// install.
    ///
    /// The install path already writes the unit after a server comes up; this is
    /// the same write reachable on its own, so an existing cluster can converge
    /// the unit without re-running the whole bootstrap.
    AdmitterInstall,
    /// Serve the worker preparation API on a blank candidate node.
    PrepServe,
    /// Answer discovery broadcasts and hand join tokens to new peers.
    ///
    /// The cluster side of zero-touch onboarding: one process per site, run by
    /// the meta-bootstrap. It never needs a node list of its own -- candidates
    /// are the trusted peers minus the nodes the apiserver already reports.
    Admitter,
    Help,
    Version,
}

/// Flags that take effect wherever they appear in the argument list.
const FLAGS: [(&str, Command); 4] = [
    ("--help", Command::Help),
    ("-h", Command::Help),
    ("--version", Command::Version),
    ("-V", Command::Version),
];

pub const USAGE: &str = "\
Cogneva 元启动引导器

用法：
    cogneva-bootstrap [选项]
    cogneva-bootstrap node-io     只用环境变量重写宿主脏页水位，不安装任何东西
    cogneva-bootstrap governance  把渲染产物里的 ResourceQuota/LimitRange apply 到集群
    cogneva-bootstrap join        以 agent 身份加入已有 K3s server（新节点自己执行）
    cogneva-bootstrap join-agent-install  安装/刷新节点侧自动入群单元（首启与重启都生效）
    cogneva-bootstrap prep-serve  在空白候选节点上提供硬件查询与 SSH 准备接口
    cogneva-bootstrap admitter    回答发现广播、给新 peer 发加入凭证（集群侧常驻）
    cogneva-bootstrap admitter-install  只安装/刷新 admitter 的 systemd 单元，不装别的

不带选项即开始安装；本机还不是 server 且发现了已有集群时，自动以 agent 加入。
安装参数一律经环境变量传入，不认参数即拒绝执行：

`node-io` 做的是安装路径里同一件事：按设备稳态写重算 `vm.dirty_bytes` /
`vm.dirty_background_bytes` 并写 `/etc/sysctl.d/99-cogneva-node-io.conf`。安装路径里那次
写入只在「集群还没起」时执行，所以宿主一旦有集群，那份文件就再也不会由安装产生——代码在
树里、文件不在盘上，两边看起来都像已经做了。这个子命令走同一个推导、同一个写入口，不需要
装任何东西；`COGNEVA_NODE_IO_*` 五个变量在这里全部必需。

`governance` 只做一件事：从 `deploy/rendered/<profile>/` 里挑出 `ResourceQuota` 与
`LimitRange` 两份多文档清单，原样 `kubectl apply`。这两类对象**随每次滚动一起下发**
（滚动前先 apply 支撑包），所以这条子命令不是它们唯一的载体，而是不等一轮滚动就能把
树里的数落到集群的那条路：没有滚动在跑的宿主、或者刚在树里抬了额度想立刻生效时用它。
profile 默认按当前集群探测，可用 `COGNEVA_GOVERNANCE_PROFILE` 指定；治理面关掉的
profile 没有可 apply 的对象，这时它以非零退出，而不是报一个「空的成功」。

    COGNEVA_CN_MIRROR=1              强制国内镜像路径（0 强制海外），缺省自动探测
    COGNEVA_BOOTSTRAP_NONINTERACTIVE=1   全程不提问（无人值守）
    COGNEVA_NODES                    节点清单（kubespray 通道）
    COGNEVA_IMAGE_REGISTRY           运行时镜像来源 registry 覆盖
    COGNEVA_REGISTRY_MIRROR_HOST     节点 registries.yaml 里要改写的镜像 host（如 localhost:30500）
    COGNEVA_REGISTRY_MIRROR_ENDPOINT 该 host 在本站的 endpoint（如 http://localhost:30510）
    COGNEVA_IMAGE_URL                运行时镜像包下载地址覆盖
    COGNEVA_REPO_ROOT                部署资产所在目录（缺省用二进制内嵌资产解包）
    COGNEVA_INTENT_CONFIG            intent_config.yaml 输出路径
    COGNEVA_MANAGEMENT_PLAN          management_plan.yaml 输出路径
    COGNEVA_NODE_IO_WRITE_BYTES_PER_SEC  实测的设备稳态写（字节/秒）；设了才写宿主脏页水位
    COGNEVA_NODE_IO_DEVICE           该读数读自哪张整盘（如 nvme0n1）
    COGNEVA_NODE_IO_WINDOW           读数取的窗口（如 5m）
    COGNEVA_NODE_IO_BUSY_PERCENT     同窗设备忙率（整数百分比）
    COGNEVA_NODE_IO_MEASURED_AT      测量时刻（UTC）

选项：
    -h, --help       打印本帮助并退出
    -V, --version    打印版本并退出";

impl Command {
    /// Parse `argv` without the program name.
    ///
    /// `Err` carries the first argument that is neither a flag nor nothing at
    /// all; the caller prints the usage and exits non-zero.
    pub fn parse<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();

        for (flag, command) in FLAGS {
            if args.iter().any(|a| a == flag) {
                return Ok(command);
            }
        }

        match args.first().map(String::as_str) {
            None => Ok(Self::Run),
            // The subcommand takes no operands: everything it reads is in the
            // environment, the same as the install. A second argument is
            // therefore rejected by name rather than dropped, for the same
            // reason the install rejects arguments it does not understand.
            Some("node-io") if args.len() == 1 => Ok(Self::NodeIo),
            Some("node-io") => Err(args[1].clone()),
            Some("governance") if args.len() == 1 => Ok(Self::Governance),
            Some("governance") => Err(args[1].clone()),
            Some("join") if args.len() == 1 => Ok(Self::Join),
            Some("join") => Err(args[1].clone()),
            Some("join-agent-install") if args.len() == 1 => Ok(Self::JoinAgentInstall),
            Some("join-agent-install") => Err(args[1].clone()),
            Some("prep-serve") if args.len() == 1 => Ok(Self::PrepServe),
            Some("prep-serve") => Err(args[1].clone()),
            Some("admitter") if args.len() == 1 => Ok(Self::Admitter),
            Some("admitter") => Err(args[1].clone()),
            Some("admitter-install") if args.len() == 1 => Ok(Self::AdmitterInstall),
            Some("admitter-install") => Err(args[1].clone()),
            Some(first) => Err(first.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        Command::parse(args.iter().copied())
    }

    #[test]
    fn no_arguments_runs_the_install() {
        assert_eq!(parse(&[]), Ok(Command::Run));
    }

    #[test]
    fn flags_resolve_wherever_they_appear() {
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["-h"]), Ok(Command::Help));
        assert_eq!(parse(&["--version"]), Ok(Command::Version));
        assert_eq!(parse(&["-V"]), Ok(Command::Version));
    }

    #[test]
    fn node_io_is_a_subcommand_with_no_operands() {
        // The one argument that is not a flag. It exists because the same write
        // sits behind the K3s installer, which returns early once a cluster is
        // up -- so on a live host the file could never be produced at all.
        assert_eq!(parse(&["node-io"]), Ok(Command::NodeIo));
        // Its operands are the environment variables, not arguments: a second
        // word is refused by name instead of being quietly ignored.
        assert_eq!(parse(&["node-io", "/etc/x"]), Err("/etc/x".into()));
        // Near miss, same rule as the flags below.
        assert_eq!(parse(&["node-ios"]), Err("node-ios".into()));
        // The join subcommand has the same shape: one word, environment in.
        assert_eq!(parse(&["join"]), Ok(Command::Join));
        assert_eq!(parse(&["join", "x"]), Err("x".into()));
        assert_eq!(
            parse(&["join-agent-install"]),
            Ok(Command::JoinAgentInstall)
        );
        assert_eq!(parse(&["join-agent-install", "x"]), Err("x".into()));
        assert_eq!(parse(&["prep-serve"]), Ok(Command::PrepServe));
        assert_eq!(parse(&["prep-serve", "x"]), Err("x".into()));
        assert_eq!(parse(&["admitter"]), Ok(Command::Admitter));
        assert_eq!(parse(&["admitter", "x"]), Err("x".into()));
        assert_eq!(parse(&["admitter-install"]), Ok(Command::AdmitterInstall));
        assert_eq!(parse(&["admitter-install", "x"]), Err("x".into()));
    }

    #[test]
    fn governance_is_a_subcommand_with_no_operands() {
        // Same shape as node-io: the operand it needs (which profile) is an
        // environment variable, so a second word is refused by name rather
        // than dropped -- a caller who wrote `governance k3s-multi` must not
        // get a successful apply of the detected profile instead.
        assert_eq!(parse(&["governance"]), Ok(Command::Governance));
        assert_eq!(parse(&["governance", "k3s-multi"]), Err("k3s-multi".into()));
        assert_eq!(parse(&["governance2"]), Err("governance2".into()));
    }

    #[test]
    fn an_unknown_argument_is_an_error_not_an_install() {
        // The shape `bootstrap.sh` hands over sits in this list: it used to
        // forward its own operands verbatim, so anything a user typed reached
        // the launcher and was discarded there.
        assert_eq!(parse(&["--cn-mirror=1"]), Err("--cn-mirror=1".into()));
        assert_eq!(parse(&["--home", "/opt/x"]), Err("--home".into()));
        assert_eq!(parse(&["install"]), Err("install".into()));
        assert_eq!(parse(&["-x"]), Err("-x".into()));
        // A near miss must not be accepted either: silently treating it as a
        // no-op flag would reintroduce the same hole one character over.
        assert_eq!(parse(&["--help-me"]), Err("--help-me".into()));
        assert_eq!(parse(&["--vers"]), Err("--vers".into()));
    }

    #[test]
    fn the_environment_surface_is_documented_in_the_usage_text() {
        // The usage text is the only place the supported settings are named;
        // a setting that disappears from it becomes undiscoverable, and the
        // caller's next guess is an argument — which this module rejects.
        for name in [
            "COGNEVA_CN_MIRROR",
            "COGNEVA_BOOTSTRAP_NONINTERACTIVE",
            "COGNEVA_NODES",
            "COGNEVA_IMAGE_REGISTRY",
            "COGNEVA_REGISTRY_MIRROR_HOST",
            "COGNEVA_REGISTRY_MIRROR_ENDPOINT",
            "COGNEVA_IMAGE_URL",
            "COGNEVA_REPO_ROOT",
            "COGNEVA_GOVERNANCE_PROFILE",
            "COGNEVA_NODE_IO_WRITE_BYTES_PER_SEC",
            "COGNEVA_NODE_IO_DEVICE",
            "COGNEVA_NODE_IO_WINDOW",
            "COGNEVA_NODE_IO_BUSY_PERCENT",
            "COGNEVA_NODE_IO_MEASURED_AT",
        ] {
            assert!(USAGE.contains(name), "usage text omits {name}");
        }
    }

    #[test]
    fn every_flag_is_documented_and_dash_shaped() {
        for (flag, _) in FLAGS {
            assert!(USAGE.contains(flag), "usage text omits flag {flag}");
            assert!(flag.starts_with('-'), "{flag} is not flag-shaped");
        }
    }
}
