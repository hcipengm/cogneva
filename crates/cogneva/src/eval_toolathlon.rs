//! toolathlon 的执行面：**一道题一个 Pod**。
//!
//! 这一列需要的不只是「跑一条命令」，而是**一台活着的环境**——postgres 常驻、MCP server
//! 常驻、外壳一步一步反复进入同一台环境。单次命令执行面里起的后台进程会随那次执行结束而
//! 消失；换成集群 Pod 原语后，同样的三件事逐条成立（`kubectl exec` 之间状态与后台进程都
//! 活着、退出码读得回来），宿主不再保留任何容器执行臂。
//!
//! 所以这一层做的是**接线**：把一道题写成一份 Pod 清单、按官方那两件脚本的顺序驱动它、
//! 把退出码与逐条检查读回来。判分规则在 `cog-eval` 那一侧（`ToolathlonJudge::grade`），
//! 在这里再写一份就是另起一份正本。
//!
//! 一道题的形状（每一处都对着官方那份 compose 的一行）：
//!
//! - 一个 `postgres` sidecar，库名/用户/口令与 compose 相同；`db/init.sql.gz` 走
//!   **官方那个机制**进库——initContainer 从 pack 镜像里把它复制进一个 `emptyDir`，那个
//!   emptyDir 挂成 postgres 的 `/docker-entrypoint-initdb.d`。不自己写导入脚本：compose 里
//!   那一行挂的就是这个目录，重新发明一遍就多一处会漂的口径。
//! - 一个 pack 容器，脚本跑在它里面。它与 postgres **共享 Pod 的网络命名空间**，所以
//!   `127.0.0.1:5432` 就是那台库——不要 Service、不要 DNS、不要给命名空间开洞。
//! - 三步都由 `kubectl exec` 驱动：等库就绪 → `preprocess/main.py` → `evaluation/main.py`。
//!   这正是常驻 Pod 环境相对于单次命令执行面的形状。

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cog_core::{SFError, SFResult, ToolDefinition, ToolExecutor};

/// 探测一条外部命令的墙：20s。
///
/// 这里探的是「这台机器上的运行时认不认某种容器能力」，命令本身是秒级。
// cap: fixed — 探的是这台机器上的运行时认不认某种容器能力，命令本身是秒级
// keep: 删掉后探容器能力永远等一个不响应的运行时；由「命令本身是秒级」兜住
const PROBE_COMMAND_WAIT: Duration = Duration::from_secs(20);

/// 等 PG Pod Ready 的轮询间隔：2s。
///
/// 总墙是 [`PG_READY_DEADLINE_SECS`]，这个数决定那个墙里最多问几次。
// cap: fixed — 总墙是 PG_READY_DEADLINE_SECS，这个数决定那个墙里最多问几次
// keep: 删掉后回到「总墙是 PG_READY_DEADLINE_SECS，这个数决定那个墙里最多问几次」所描述的情形；由这条约定兜住
const POD_READY_POLL_INTERVAL: Duration = Duration::from_secs(2);
use cog_eval::{
    tools_bound_to, CaseEnv, EvalCase, ExecSeam, ToolFactory, ToolathlonBackend, ToolathlonCheck,
    ToolathlonReport,
};

use crate::eval_mcp_in_pod::{
    connect_declared, read_server_configs, sh_quote as shq, ServerPaths, ToolFace,
};
use crate::eval_toolathlon_local::LocalTools;

/// pack 镜像里的工作根。官方 compose 里 agent 容器就是 `working_dir: /workspace`。
const CONTAINER_WORK_DIR: &str = cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH;
/// 题树在**容器里**的根。镜像把整棵 gym 复制进 `/workspace`（`COPY . .`），所以它的
/// `tasks/finalpool/` 就是这里——与外壳读 case 时用的宿主路径 `TOOLATHLON_TASKS_DIR` 是
/// **同一棵树的两处名字**，所以两处都由常量给，不各写一遍字面量。
const CONTAINER_TASKS_DIR: &str = "/workspace/tasks/finalpool";
/// pack 镜像里那支 venv。Dockerfile 把 `uv venv /opt/venv` 建在 `/workspace` 外面
/// （免得被卷挂载盖住），并把它放在 `PATH` 最前。
const CONTAINER_PYTHON: &str = "/opt/venv/bin/python";
/// 库的就绪判据落点。走 `PATH` 不写绝对路径：它由 apt 的 `postgresql-client` 装进来，
/// 位置不是这份代码该记住的事——记错了症状是「等库等满 300 秒然后报连不上」。
const CONTAINER_PG_ISREADY: &str = "pg_isready";
/// 这道题的 agent 工作区（容器内）。评估脚本按 `--agent_workspace` 读它，
/// 要写的产物也落在这里——所以**两个方向用的是同一个常量**。
pub(crate) const CONTAINER_AGENT_WORKSPACE: &str = "/workspace/cogneva-eval/agent_workspace";
/// 上游那 25 份 MCP server 配置在镜像里的位置。`COPY . .` 把整棵 gym 放进
/// `/workspace`，所以它就是 `configs/mcp_servers/`——题面用的 server 名要在这一堆里找。
const CONTAINER_MCP_CONFIGS_DIR: &str = "/workspace/configs/mcp_servers";
/// 编译好的 local server 在镜像里的位置。
///
/// 它**不是** Python 那个缺省值 `./local_servers`：Dockerfile 把依赖装进
/// `/opt/local_servers`（`/workspace` 会被卷盖住），而 compose、`run_parallel.sh`、
/// `scripts/run_containerized.sh` 三处**都**显式给 `LOCAL_SERVERS_PATH=/opt/local_servers`。
/// 配置里的 `${local_servers_paths}` 是按这个值替换的，所以这一处同时是 Pod env 与
/// 占位符替换的来源——两处各写一遍就等于有第二份会漂的定义。
const CONTAINER_LOCAL_SERVERS: &str = "/opt/local_servers";
/// initContainer 复制 `db/init.sql.gz` 的中转目录（emptyDir）。
const INIT_VOLUME_DIR: &str = "/cogneva-initdb";
/// compose 里那一行挂的就是这个目录，postgres 官方入口脚本自己会处理 `.gz`。
const PG_INITDB_DIR: &str = "/docker-entrypoint-initdb.d";
const INIT_SQL_IN_IMAGE: &str = "/workspace/db/init.sql.gz";

/// 库名/用户/口令：与官方 compose 逐字相同。改这三个字面量就是把这道题换了一道题。
const PG_DATABASE: &str = "toolathlon_gym";
const PG_USER: &str = "eigent";
const PG_PASSWORD: &str = "camel";

/// pack 镜像在集群内 registry 上的仓库名与标签。镜像进集群的正路是
/// `buildah push … <registry>/toolathlon-pack:<tag>`，集群里的 Pod 按同一个名字拉。
///
/// 只有这两个是这一列的命名，端点不是：端口取自 `clusterRegistry.nodePort` 声明在
/// Service 上的那个数，写进代码就成了第二个副本——chart 挪了端口之后，Pod 去拉一个
/// 没人听的地址，读起来像「镜像没推上去」。
const PACK_IMAGE_REPO: &str = "toolathlon-pack";
const PACK_IMAGE_TAG: &str = "latest";
/// 声明节点端口的那只 Service。端口名与 bootstrap 播种时读的是同一个。
const REGISTRY_SERVICE: &str = cog_core::topology::REGISTRY;
/// postgres sidecar 的镜像。compose 写的是 `postgres:15`。
const DEFAULT_PG_IMAGE: &str = "docker.io/library/postgres:15";

/// 起一台 Pod、驱动它、回收它。整条命令从这一个旋钮读，所以指到另一台机器、换一个二进制
/// 都不用改代码。默认先试 `sudo -n kubectl`：这台宿主上普通用户读不到 kubeconfig。
const ENV_KUBECTL: &str = "COGNEVA_EVAL_KUBECTL";
const ENV_NAMESPACE: &str = "COGNEVA_EVAL_TOOLATHLON_NAMESPACE";
const ENV_PACK_IMAGE: &str = "COGNEVA_EVAL_TOOLATHLON_IMAGE";
const ENV_PG_IMAGE: &str = "COGNEVA_EVAL_TOOLATHLON_PG_IMAGE";
/// pack 容器的 limits 覆盖位。两个必须一起给：它们是一对，单独改一个只会在额度
/// 或内存的另一侧撞墙（额度按 limits 求和，内存不够则是 OOM）。
const ENV_PACK_CPU_LIMIT: &str = "COGNEVA_EVAL_TOOLATHLON_CPU_LIMIT";
const ENV_PACK_MEMORY_LIMIT: &str = "COGNEVA_EVAL_TOOLATHLON_MEMORY_LIMIT";
/// 运行时的开关：设成 `off` 就是这一次不接。
const ENV_RUNTIME: &str = "COGNEVA_EVAL_TOOLATHLON_RUNTIME";

/// 等库就绪的上界（秒）。超过就报「库没起来」，不是继续跑下去把每一格都判成错。
// cap: fixed — 超过就报「库没起来」，不是继续跑下去把每一格都判成错
// keep: 删掉后库没起来也继续跑，把每一格都判成错；由「超过就报库没起来」兜住
// wall: 等=评测库起来 / 等不到=这一次评测报「库没起来」并结束，不继续跑下去把每一格都判成错——那些格子会说谎，说模型答错了 / 续跑=能，重来是一次新的评测
const PG_READY_DEADLINE_SECS: u64 = 300;

/// pack 容器（跑题的那一个）的 limits。**这两个数是被额度逼出来的，不是拍的**：
/// 命名空间的 `ResourceQuota` 按 limits 求和，而平台的常驻服务已经占掉其中七成半
/// （实测 18100m / 23 CPU、41.6 / 46 GiB），剩不到 5 CPU / 4.4 GiB。
/// 超过它就是 API server 直接 403，一题都跑不起来——比「跑得慢」更糟，所以这里取余量，
/// 不取「这道题最多能用多少」：pack 2 CPU ＋ sidecar 1 CPU ＝ 3 CPU，剩下的额度还容得下
/// 第二台 Pod 同时跑，而按 4 CPU 写就只容得下一台。两个值成对给：单独抬一个只会换一种
/// 方式撞墙。
/// 内存 3 GiB 有真跑支撑：3 GiB 的 Pod 里一道真题的 `preprocess/main.py` 6 秒、
/// `evaluation/main.py` 2 秒跑完。CPU 没有同等的读数——那次跑的是 3 CPU 的 Pod，
/// 2 CPU 是按「跑得动同一类脚本」外推的上界，不是量出来的下界。
const DEFAULT_PACK_CPU_LIMIT: &str = "2";
const DEFAULT_PACK_MEMORY_LIMIT: &str = "3Gi";
/// postgres sidecar 的 limits。它只装一道题要用的那点数据，1 CPU / 1 GiB 与探针同一档——
/// 探针那台在 1 CPU 下把一道真题的库初始化跑完了。
const DEFAULT_PG_CPU_LIMIT: &str = "1";
const DEFAULT_PG_MEMORY_LIMIT: &str = "1Gi";

/// 一次 `kubectl` 调用的结局。
#[derive(Debug, Clone)]
pub(crate) struct RunOutcome {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    /// `None` ＝ 被信号打断，没拿到退出码。
    pub(crate) code: Option<i32>,
}

/// 一次 `exec` 调用的身份。看门狗按 id 记「上一次产出是什么时候」，两条并发的命令
/// 共用一个 id 时，一边的输出会把另一边的静默盖掉。
pub(crate) fn next_exec_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 这台宿主上的一台 Pod。`kubectl` 前缀在构造时**探**出来，不写死。
pub struct PodRuntime {
    prefix: Vec<String>,
    namespace: String,
}

impl PodRuntime {
    /// 按环境接上一台「能起 Pod 的机器」。`Ok(None)` ＝ 这台宿主上没有可用的 kubectl、
    /// 或者这次显式关掉了它。两种情况都不该拦住别的列跑，由调用方记进缺席声明。
    pub async fn detect() -> anyhow::Result<Option<Self>> {
        if std::env::var(ENV_RUNTIME)
            .map(|v| v.trim().eq_ignore_ascii_case("off"))
            .unwrap_or(false)
        {
            return Ok(None);
        }
        let namespace = std::env::var(ENV_NAMESPACE)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            // 命名空间是部署声明的：进程读不到 chart，所以编译期那一份副本只在
            // `cog_core::topology` 里有一处，这里读它而不是再抄一个名字——抄的那个
            // 在 `--set global.namespace` 之后仍然去建旧名字的命名空间，而错法读起来
            // 像「评估环境起不来」。
            .unwrap_or_else(|| cog_core::topology::DEFAULT_NAMESPACE.to_string());

        let candidates: Vec<Vec<String>> = match std::env::var(ENV_KUBECTL) {
            Ok(raw) if !raw.trim().is_empty() => {
                vec![raw.split_whitespace().map(str::to_string).collect()]
            }
            _ => vec![
                vec!["sudo".into(), "-n".into(), "kubectl".into()],
                vec!["kubectl".into()],
            ],
        };
        for prefix in candidates {
            if prefix.is_empty() {
                continue;
            }
            if probe(&prefix, &namespace).await {
                return Ok(Some(Self { prefix, namespace }));
            }
        }
        Ok(None)
    }

    fn command(&self) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.prefix[0]);
        cmd.args(&self.prefix[1..]);
        cmd.arg("-n").arg(&self.namespace);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        cmd
    }

    /// 拼一台不走环境探测的 runtime，只给单测用。
    ///
    /// [`Self::detect`] 要真跟集群说上话才返回 `Some`，所以它的结果**依赖这台机器当前
    /// 的状态**——拿它去钉 argv 的形状，测的就不是 argv 了。argv 是纯函数，给它一组
    /// 固定的前缀就能钉住。
    #[cfg(test)]
    pub(crate) fn for_test(prefix: Vec<String>, namespace: &str) -> Self {
        Self {
            prefix,
            namespace: namespace.to_string(),
        }
    }

    /// 跑一条 `kubectl` 命令。停住是**失败**不是空结果：吞掉它，这一格的分就读成
    /// 「模型没做对」，而真相是「这台机器没跑完」。
    ///
    /// 判「停住」读的是这条命令**还在不在产出**，不是它跑了多久（2026-11-10 拆掉
    /// 按钟的 `self.timeout`）：进程每写出一段输出就是一拍，判据在
    /// `cog_core::progress` 里与编排侧回收、执行路由守护共用同一条。所以一道起库、
    /// 导入、跑前处理、再判分的题——每一步都在印东西——不会被判，而一条一声不响
    /// 卡住的命令会，判词里带着两个实数（静默多久、实测窗口多少），读的人能复算它。
    pub(crate) async fn exec(&self, args: &[String]) -> anyhow::Result<RunOutcome> {
        let mut cmd = self.command();
        cmd.args(args).kill_on_drop(true);
        // 一次调用一个身份：并发跑的两条命令共用 id 时，一条的输出会被读成另一条
        // 「还在动」，于是两条都永远不会被判停住。
        let id = format!("eval-toolathlon:{}", next_exec_id());
        let out = match cog_core::progress::run_child_watched(cmd, &id).await {
            Ok(cog_core::progress::ChildOutcome::Exited(out)) => out,
            Err(e) => {
                anyhow::bail!("cannot run `{}`: {e}", self.prefix.join(" "))
            }
        };
        Ok(RunOutcome {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code(),
        })
    }

    /// 集群内 registry 的节点端口，读自清单声明它的那只 Service。
    ///
    /// 端口名取 `registry` 而不是序号：同一个 Service 上还挂着监控抓取面，序号是
    /// 排版，名字才是声明。读不到就报错，不退回任何写死的端口——那一退，Pod 会去拉
    /// 一个没人听的地址，报的是 ImagePullBackOff，看着像镜像没推上去。
    async fn registry_node_port(&self) -> anyhow::Result<u16> {
        let out = self
            .exec(&[
                "get".into(),
                "service".into(),
                REGISTRY_SERVICE.into(),
                "-o".into(),
                "jsonpath={.spec.ports[?(@.name==\"registry\")].nodePort}".into(),
            ])
            .await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "读不到 {REGISTRY_SERVICE} 这只 Service（kubectl 退出码 {:?}）：{}。\
                 起 Pod 的镜像名用它在节点上声明的那个端口，设 {ENV_PACK_IMAGE} 可以直接给名字",
                out.code,
                out.stderr.trim()
            );
        }
        let text = out.stdout.trim();
        let port: u16 = text.parse().map_err(|_| {
            anyhow::anyhow!(
                "{REGISTRY_SERVICE} 没给出节点端口（读到 {text:?}）：这不是 NodePort 形态，\
                 或者 clusterRegistry.nodePort 没渲染进 Service；设 {ENV_PACK_IMAGE} 可以直接给名字"
            )
        })?;
        if port == 0 {
            anyhow::bail!(
                "{REGISTRY_SERVICE} 的节点端口读成 0（读到 {text:?}），这不是一个能拨的端口"
            );
        }
        Ok(port)
    }

    /// 这只配额此刻的 `(used, hard)`，两维都只取 limits。
    ///
    /// `Ok(None)` ＝ 命名空间里没有这只配额（治理关掉了，或者这不是那套安装）：
    /// 那时没有额度要抬，Pod 建不建得上由准入自己回答，这里不去替它编一个额度。
    /// 但那是 apiserver 明确答 `NotFound` 才成立的读法：一次 403、一次连不上、一条
    /// 被信号打断的命令都没读成，把没读成写成「没有这只配额」，这台机器就会在不知道
    /// 额度的情况下继续往下走。
    async fn quota(&self) -> anyhow::Result<Option<(Quota, Quota)>> {
        let out = self
            .exec(&[
                "get".into(),
                "resourcequota".into(),
                QUOTA_NAME.into(),
                "-o".into(),
                "json".into(),
            ])
            .await?;
        if out.code != Some(0) {
            if quota_is_absent(&out) {
                return Ok(None);
            }
            anyhow::bail!(
                "读不到 {QUOTA_NAME} 这只配额（kubectl 退出码 {:?}）：{}。\
                 没读成不等于「没有这只配额」——后者是治理关掉的说法",
                out.code,
                out.stderr.trim()
            );
        }
        let doc: serde_json::Value = serde_json::from_str(&out.stdout)
            .map_err(|e| anyhow::anyhow!("resourcequota {QUOTA_NAME}: {e}"))?;
        // 两维都要求是一个读得出来的量：缺了记 0，抬额度那一步就会从一个「用量是 0」
        // 的假读数出发。
        let side = |pointer: &str| -> anyhow::Result<Quota> {
            // `doc[pointer]` 只按**整串**键名查，`"/status/used"` 于是永远查不到，
            // 两维每次都读成 0——上面那两个 `unwrap_or(0)` 恰好把这件事盖住了。
            let map = doc.pointer(pointer).ok_or_else(|| {
                anyhow::anyhow!("resourcequota {QUOTA_NAME} has no {pointer}: {doc}")
            })?;
            let dimension = |field: &str, parse: fn(&str) -> Option<u64>| -> anyhow::Result<u64> {
                let text = map[field].as_str().ok_or_else(|| {
                    anyhow::anyhow!("resourcequota {QUOTA_NAME} has no {pointer}.{field}: {doc}")
                })?;
                parse(text).ok_or_else(|| {
                    anyhow::anyhow!(
                        "resourcequota {QUOTA_NAME} {pointer}.{field} is not a quantity: {text:?}"
                    )
                })
            };
            Ok(Quota {
                cpu: dimension("limits.cpu", cpu_millis)?,
                memory: dimension("limits.memory", mem_bytes)?,
            })
        };
        Ok(Some((side("/status/used")?, side("/spec/hard")?)))
    }

    /// 把配额的 limits 两维抬到给的那组数（只抬、不降：降是下一次交付的事，
    /// 那一次带着投影出来的额度一起落地）。
    async fn raise_quota(&self, to: Quota) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "spec": { "hard": {
                "limits.cpu": cpu_text(to.cpu),
                "limits.memory": mem_text(to.memory),
            }}
        });
        let out = self
            .exec(&[
                "patch".into(),
                "resourcequota".into(),
                QUOTA_NAME.into(),
                "--type=merge".into(),
                "-p".into(),
                body.to_string(),
            ])
            .await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot raise {QUOTA_NAME} to {} / {}: {}",
                cpu_text(to.cpu),
                mem_text(to.memory),
                tail(&out.stderr, 400)
            );
        }
        Ok(())
    }

    /// 一条**长命**的 `kubectl exec -i` 的程序与参数，交给 stdio 传输去起。
    ///
    /// 与 [`Self::exec`] 的差别只在寿命，不在命令：那条等一条命令跑完再把输出取回来，
    /// 这条要一直握着两根管子（本地写的是远端程序的 stdin，读的是它的 stdout），整场
    /// 对话共用一次 exec。所以它不能走 [`Self::exec`]——那个函数在命令结束时就把
    /// 管子的两端都收了。
    ///
    /// `-i` 是这条的全部要点：没有它，本地这侧写不进去，远端 server 读不到请求。
    pub fn stdio_exec_argv(
        &self,
        pod: &str,
        container: &str,
        remote_script: &str,
    ) -> (String, Vec<String>) {
        let mut args: Vec<String> = self.prefix[1..].to_vec();
        args.push("-n".into());
        args.push(self.namespace.clone());
        args.extend(["exec".into(), "-i".into(), pod.into()]);
        // 容器名显式给：一个 Pod 里不止一个容器（还有库），靠默认选中的那个是别人
        // 的规则，选中谁不该由集群决定。
        args.extend(["-c".into(), container.into()]);
        // `--` 之后按 argv **逐字**交给远端，不经任何 shell 解释——远端那条命令串自己
        // 要不要 shell 是它的事（本列要 `/bin/sh -c`，因为 cwd/env 只能写在串里）。
        args.extend([
            "--".into(),
            "/bin/sh".into(),
            "-c".into(),
            remote_script.to_string(),
        ]);
        (self.prefix[0].clone(), args)
    }
}

/// 这个前缀能不能真把这一列的题跑起来。
///
/// 探的必须是**它接下来要做的那个动作的权限**。旧版本跑 `get namespace <n> -o name`：
/// 读的是命名空间这个资源，而这一列真正要做的是 `apply` 建 Pod、`exec` 进去。
/// RBAC 里 `get namespaces` 与 `create pods` 是两条独立授权，一个只读身份（观测、审计、
/// 任何 `view` ClusterRole）能过旧探针，然后在第一道题上拿 403——480 例于是从「这一列没有
/// 后端」变成「480 例跑错了」，而报表里这两格是要分开的。
/// `auth can-i create pods` 问的就是建 Pod 这个动作，答案只有 `yes`/`no`，不需要解析正文。
async fn probe(prefix: &[String], namespace: &str) -> bool {
    let mut cmd = tokio::process::Command::new(&prefix[0]);
    cmd.args(&prefix[1..])
        .args(["-n", namespace, "auth", "can-i", "create", "pods"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(child) = cmd.kill_on_drop(true).spawn() else {
        return false;
    };
    // roundtrip: 一次探测命令
    match tokio::time::timeout(PROBE_COMMAND_WAIT, child.wait_with_output()).await {
        // 有的版本对 `no` 也退 0，所以判输出而不只判退出码；反过来 `yes` 却退非 0
        // 只可能是包装脚本出错，那时也不能算「能建」。
        Ok(Ok(out)) => {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .eq_ignore_ascii_case("yes")
        }
        _ => false,
    }
}

/// 一道题的 Pod 名字。
///
/// 题名里的字符集实测在 503 道题里只有 `[a-z0-9-]`，但**判据不能建在「实测如此」上**——
/// 出一道上游新加的名字带下划线或点，`kubectl` 会拿一条与题无关的报错把这一格判成失败。
/// 所以这里把不合法字符一律换成 `-`，再截尾，再接 8 位十六进制：那 8 位来自题号，所以
/// 两道长题名前缀撞在一起时仍分得开，重跑同一题时又是同一个名字（同名先删再建，
/// 上一次跑剩下的半成品不该拦住这一次）。
fn pod_name(case_id: &str) -> String {
    let mut safe: String = case_id
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
                c
            } else if c.is_ascii_uppercase() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while safe.starts_with('-') || safe.ends_with('-') {
        safe = safe.trim_matches('-').to_string();
    }
    if safe.len() > 40 {
        safe.truncate(40);
        while safe.ends_with('-') {
            safe.pop();
        }
    }
    let digest = short_hash(case_id);
    format!("ta-{safe}-{digest}")
}

/// 名册里那 8 位十六进制。用仓库里已有的 sha256，不引新依赖。
fn short_hash(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..4])
}

/// 一道题在容器里的目录。
fn container_task_dir(case: &EvalCase) -> String {
    format!("{CONTAINER_TASKS_DIR}/{}", case.name)
}

fn validate_case_name(case: &EvalCase) -> anyhow::Result<()> {
    let name = case.name.as_str();
    let components: Vec<_> = std::path::Path::new(name).components().collect();
    if name.trim() != name
        || name.is_empty()
        || !matches!(components.as_slice(), [std::path::Component::Normal(_)])
    {
        anyhow::bail!(
            "toolathlon case name {:?} must be one plain path segment",
            case.name
        );
    }
    Ok(())
}

/// 判分脚本要读的 groundtruth 目录。它在题目录里，跟着镜像走。
fn container_groundtruth_dir(case: &EvalCase) -> String {
    format!("{}/groundtruth_workspace", container_task_dir(case))
}

/// 一台 Pod 的资源上限。四个值都从构造时的那次探测/覆盖读进来，不在这里写第二遍。
#[derive(Debug, Clone, PartialEq, Eq)]
struct PodLimits {
    pack_cpu: String,
    pack_memory: String,
    pg_cpu: String,
    pg_memory: String,
}

impl Default for PodLimits {
    fn default() -> Self {
        Self {
            pack_cpu: DEFAULT_PACK_CPU_LIMIT.to_string(),
            pack_memory: DEFAULT_PACK_MEMORY_LIMIT.to_string(),
            pg_cpu: DEFAULT_PG_CPU_LIMIT.to_string(),
            pg_memory: DEFAULT_PG_MEMORY_LIMIT.to_string(),
        }
    }
}

fn validate_pod_limits(limits: &PodLimits) -> anyhow::Result<()> {
    for (what, cpu, memory) in [
        ("pack", &limits.pack_cpu, &limits.pack_memory),
        ("postgres", &limits.pg_cpu, &limits.pg_memory),
    ] {
        let cpu_ok = cpu_millis(cpu).is_some_and(|millis| millis > 0);
        let memory_ok = mem_bytes(memory).is_some_and(|bytes| bytes > 0);
        if !cpu_ok || !memory_ok {
            anyhow::bail!(
                "toolathlon {what} pod limits must be positive quantities: cpu={cpu:?} memory={memory:?}"
            );
        }
    }
    Ok(())
}

/// 一份 Pod 清单。纯函数、吃两个镜像名、一个 Pod 名和一组资源上限，所以它的形状能被单测直接钉住。
///
/// 写 JSON 不写 YAML：`kubectl` 两条都收，而 JSON 是 serde_json 直接吐出来的，
/// 少引一个 YAML 依赖、也少一处手写缩进会错的地方。
fn manifest(pod: &str, pack_image: &str, pg_image: &str, limits: &PodLimits) -> serde_json::Value {
    let labels = serde_json::json!({
        // 一个新 component：现网那 5 条 NetworkPolicy 全部按这个键收窄，所以这台 Pod
        // **一条都不被选中**——同命名空间内的默认放行就是它要的网。这不是绕过策略，
        // 是策略本来就没打算管这一族。
        (cog_core::topology::LABEL_COMPONENT): "eval-toolathlon",
        (cog_core::topology::LABEL_NAME): pod,
    });
    serde_json::json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": { "name": pod, "labels": labels },
        "spec": {
            "restartPolicy": "Never",
            // 这台 Pod 里的程序不需要跟 API server 说话；不发令牌。
            "automountServiceAccountToken": false,
            "terminationGracePeriodSeconds": 1,
            "volumes": [
                { "name": "initdb", "emptyDir": {} }
            ],
            "initContainers": [{
                "name": "seed-initdb",
                "image": pack_image,
                // 复制官方那份 init 脚本，让 postgres 自己的入口脚本去加载它——
                // compose 里挂的就是同一个目录、同一个文件。
                "command": ["/bin/sh", "-c", format!("cp {INIT_SQL_IN_IMAGE} {INIT_VOLUME_DIR}/init.sql.gz")],
                "volumeMounts": [{ "name": "initdb", "mountPath": INIT_VOLUME_DIR }],
                "resources": {
                    "requests": { "cpu": "50m", "memory": "64Mi" },
                    "limits": { "cpu": "500m", "memory": "256Mi" }
                }
            }],
            "containers": [
                {
                    "name": "postgres",
                    "image": pg_image,
                    "env": [
                        { "name": "POSTGRES_DB", "value": PG_DATABASE },
                        { "name": "POSTGRES_USER", "value": PG_USER },
                        { "name": "POSTGRES_PASSWORD", "value": PG_PASSWORD },
                        { "name": "PGDATA", "value": "/var/lib/postgresql/data/pgdata" }
                    ],
                    "ports": [{ "containerPort": 5432 }],
                    "volumeMounts": [{ "name": "initdb", "mountPath": PG_INITDB_DIR }],
                    "resources": {
                        "requests": { "cpu": "200m", "memory": "256Mi" },
                        "limits": { "cpu": limits.pg_cpu, "memory": limits.pg_memory }
                    }
                },
                {
                    "name": "app",
                    "image": pack_image,
                    "imagePullPolicy": "Always",
                    "workingDir": CONTAINER_WORK_DIR,
                    // 常驻：Pod 活着的时候这里要有个进程，好让 `kubectl exec` 进得来。
                    "command": ["/bin/sh", "-c", "while true; do sleep 30; done"],
                    "env": [
                        // 与 compose 的 `PGHOST: postgres` 等价：两者共享 Pod 的网络命名空间.
                        { "name": "PGHOST", "value": "127.0.0.1" },
                        { "name": "PGPORT", "value": "5432" },
                        { "name": "PGUSER", "value": PG_USER },
                        { "name": "PGPASSWORD", "value": PG_PASSWORD },
                        { "name": "PGDATABASE", "value": PG_DATABASE },
                        { "name": "LOCAL_SERVERS_PATH", "value": CONTAINER_LOCAL_SERVERS },
                        { "name": "PYTHON_BIN", "value": CONTAINER_PYTHON }
                    ],
                    "resources": {
                        "requests": { "cpu": "200m", "memory": "512Mi" },
                        "limits": { "cpu": limits.pack_cpu, "memory": limits.pack_memory }
                    }
                }
            ]
        }
    })
}

/// 命名空间那只额度：评测台的 Pod 与渲染集里的工作负载记在同一只上。
const QUOTA_NAME: &str = cog_core::topology::QUOTA;

/// 一道题在额度上占多少。CPU 按千分之一核、内存按字节，都是整数——额度这一维
/// 只需要比大小，浮点只会在这里制造一次"看起来相等"的误判。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Quota {
    cpu: u64,
    memory: u64,
}

fn scaled_quantity(value: f64, factor: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * factor).round();
    if !scaled.is_finite() || scaled >= u64::MAX as f64 {
        return None;
    }
    Some(scaled as u64)
}

fn cpu_millis(text: &str) -> Option<u64> {
    let text = text.trim();
    if let Some(milli) = text.strip_suffix('m') {
        return milli.parse().ok();
    }
    // 不带后缀就是整数核。带小数（`0.5`）也收：kubectl 打印的 used 两种都有。
    let cores: f64 = text.parse().ok()?;
    scaled_quantity(cores, 1000.0)
}

fn cpu_text(millis: u64) -> String {
    format!("{millis}m")
}

/// `get resourcequota` 没拿到 0 时：这一格是「没这只配额」，还是「没问出来」。
///
/// 只有 apiserver 明确答 `NotFound`（带退出码 1）才是前者。403（没有读配额的权限）、
/// 连不上、被信号打断（没有退出码）都是后者——把它们读成「没有这只配额」，这台机器
/// 就会在不知道额度的情况下继续往下走。
fn quota_is_absent(out: &RunOutcome) -> bool {
    out.code == Some(1) && (out.stderr.contains("NotFound") || out.stderr.contains("not found"))
}

fn mem_bytes(text: &str) -> Option<u64> {
    let text = text.trim();
    for (suffix, factor) in [
        ("Ki", 1u64 << 10),
        ("Mi", 1u64 << 20),
        ("Gi", 1u64 << 30),
        ("Ti", 1u64 << 40),
        ("Pi", 1u64 << 50),
        ("Ei", 1u64 << 60),
        ("k", 1_000),
        ("M", 1_000_000),
        ("G", 1_000_000_000),
        ("T", 1_000_000_000_000),
        ("P", 1_000_000_000_000_000),
        ("E", 1_000_000_000_000_000_000),
    ] {
        if let Some(number) = text.strip_suffix(suffix) {
            let value: f64 = number.parse().ok()?;
            return scaled_quantity(value, factor as f64);
        }
    }
    text.parse::<u64>().ok().or_else(|| {
        let value = text.parse::<f64>().ok()?;
        scaled_quantity(value, 1.0)
    })
}

fn mem_text(bytes: u64) -> String {
    bytes.to_string()
}

/// 一台 Pod 的 `spec` 在额度上占多少：业务容器求和，再与 init 取大者——与
/// kubelet 记账一致（init 容器跑完就没了，同时存在的只有业务容器）。
///
/// 只算 limits：这只配额按 limits 记账。数量从**这台 Pod 自己的清单**里读，所以
/// 它跟着清单走——调用方把 `--pack-cpu` 调大，这里跟着变大，不需要谁再改一个数。
fn pod_demand(doc: &serde_json::Value) -> anyhow::Result<Quota> {
    fn tally(items: Option<&Vec<serde_json::Value>>) -> anyhow::Result<Quota> {
        let mut total = Quota::default();
        for item in items.into_iter().flatten() {
            let limits = &item["resources"]["limits"];
            let quantity = |field: &str, parse: fn(&str) -> Option<u64>| -> anyhow::Result<u64> {
                match limits.get(field) {
                    None | Some(serde_json::Value::Null) => Ok(0),
                    Some(serde_json::Value::String(text)) => parse(text).ok_or_else(|| {
                        anyhow::anyhow!("pod limit {field}={text:?} is not a valid quantity")
                    }),
                    Some(other) => Err(anyhow::anyhow!(
                        "pod limit {field} is not a quantity string: {other}"
                    )),
                }
            };
            total.cpu = total.cpu.saturating_add(quantity("cpu", cpu_millis)?);
            total.memory = total.memory.saturating_add(quantity("memory", mem_bytes)?);
        }
        Ok(total)
    }

    let containers = tally(doc["spec"]["containers"].as_array())?;
    let init = tally(doc["spec"]["initContainers"].as_array())?;
    Ok(Quota {
        cpu: containers.cpu.max(init.cpu),
        memory: containers.memory.max(init.memory),
    })
}

/// 要让这台 Pod 进得去，`hard` 至少要抬到多少；现在的额度已经装得下就返回
/// `None`——`None` 是"什么都没动"，不是"抬到 0"。
///
/// 判据是 `used + 这台 Pod ≤ hard`，每一项都从集群上读：used 是此刻**已经在
/// 额度里的人**，want 是这台 Pod 自己的清单。写下来的预算做不到这一点——它既
/// 不知道此刻谁在跑，也不知道调用方把容器的 limits 调成了多少。
fn widen_needed(used: Quota, hard: Quota, want: Quota) -> Option<Quota> {
    let target = Quota {
        cpu: hard.cpu.max(used.cpu.saturating_add(want.cpu)),
        memory: hard.memory.max(used.memory.saturating_add(want.memory)),
    };
    (target != hard).then_some(target)
}

/// 判分脚本 stdout 里那两种行 → 逐条检查。
///
/// 认的是 `[PASS] <名字>` 与 `[FAIL] <名字>[: 细节]` 两种**形状**，不是「这行里有没有
/// `PASS`」——脚本自己的散文（比如 `Overall: 3/5 checks passed`）里也会出现这个词，
/// 按裸子串判会把统计行读成一条叫 `Overall` 的检查。
fn parse_checks(stdout: &str) -> Vec<ToolathlonCheck> {
    let mut checks = Vec::new();
    for line in stdout.lines() {
        let line = line.trim_start();
        let (passed, rest) = if let Some(rest) = line.strip_prefix("[PASS]") {
            (true, rest)
        } else if let Some(rest) = line.strip_prefix("[FAIL]") {
            (false, rest)
        } else {
            continue;
        };
        let name = rest.split(':').next().unwrap_or("").trim();
        if name.is_empty() {
            continue;
        }
        checks.push(ToolathlonCheck {
            name: name.to_string(),
            passed,
        });
    }
    checks
}

/// 一次评估跑完之后的回报。判词只看退出码（`ToolathlonJudge::grade` 那一侧），
/// 逐条检查只给归因用——但退出码与检查**必须都从同一次跑里读出来**。
fn report_from(out: &RunOutcome) -> ToolathlonReport {
    ToolathlonReport {
        exit_code: out.code.unwrap_or(-1),
        checks: parse_checks(&out.stdout),
        raw: format!("{}{}", out.stdout, out.stderr),
    }
}

/// toolathlon 的后端：一道题一个 Pod。
pub struct PodToolathlonBackend {
    runtime: Arc<PodRuntime>,
    pack_image: String,
    pg_image: String,
    limits: PodLimits,
}

impl PodToolathlonBackend {
    /// 按环境接上这台机器。镜像名也从环境读：pack 的默认值由集群自己给的节点端口
    /// 拼出来，postgres 那个是公开镜像。
    pub async fn detect() -> anyhow::Result<Option<Self>> {
        let Some(runtime) = PodRuntime::detect().await? else {
            return Ok(None);
        };
        let image_or = |key: &str, fallback: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| fallback.to_string())
        };
        // pack 镜像落在集群内 registry 的节点端口上，那个端口是部署面声明的：
        // 环境里没直接给名字时读 Service，读不到就报错（见 registry_node_port）。
        let declared_pack = std::env::var(ENV_PACK_IMAGE)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let pack_image = match declared_pack {
            Some(image) => image,
            None => format!(
                "localhost:{}/{PACK_IMAGE_REPO}:{PACK_IMAGE_TAG}",
                runtime.registry_node_port().await?
            ),
        };
        let defaults = PodLimits::default();
        let limits = PodLimits {
            pack_cpu: image_or(ENV_PACK_CPU_LIMIT, &defaults.pack_cpu),
            pack_memory: image_or(ENV_PACK_MEMORY_LIMIT, &defaults.pack_memory),
            pg_cpu: defaults.pg_cpu,
            pg_memory: defaults.pg_memory,
        };
        validate_pod_limits(&limits)?;
        Ok(Some(Self {
            runtime: Arc::new(runtime),
            pack_image,
            pg_image: image_or(ENV_PG_IMAGE, DEFAULT_PG_IMAGE),
            limits,
        }))
    }

    /// 起一台 Pod 并等它两个容器都就绪。
    async fn start(&self, case: &EvalCase) -> anyhow::Result<Arc<ToolathlonPod>> {
        let name = pod_name(&case.id);
        let pod = Arc::new(ToolathlonPod {
            runtime: self.runtime.clone(),
            name: name.clone(),
            raised: std::sync::Mutex::new(None),
        });
        // 同名先清掉：上一次跑留下的半成品会让这一次的 apply 直接失败。
        pod.remove().await;

        let path = manifest_path(&name);
        let result: anyhow::Result<Arc<ToolathlonPod>> = async {
            let doc = manifest(&name, &self.pack_image, &self.pg_image, &self.limits);
            std::fs::write(&path, doc.to_string())
                .map_err(|e| anyhow::anyhow!("cannot write {}: {e}", path.display()))?;
            // 这台 Pod 不在渲染集里，额度没替它留位置：按它自己的清单把额度抬到装得
            // 下，跑完由 `remove()` 放回去。抬不动就当作这一格失败——让 apply 去撞
            // 准入也能撞出同样的结局，但那时候报的是配额里一个数量，读不出是这一步。
            if let Some((used, hard)) = self.runtime.quota().await? {
                if let Some(target) = widen_needed(used, hard, pod_demand(&doc)?) {
                    self.runtime.raise_quota(target).await.map_err(|e| {
                        anyhow::anyhow!(
                            "{} does not fit the namespace ceiling and it cannot be widened \
                             for this pod: {e}",
                            name
                        )
                    })?;
                    *pod.raised.lock().expect("quota guard") = Some(hard);
                }
            }
            let out = self
                .runtime
                .exec(&["apply".into(), "-f".into(), path.display().to_string()])
                .await?;
            if out.code != Some(0) {
                anyhow::bail!(
                    "cannot create the pod for {}: {}",
                    case.id,
                    tail(&out.stderr, 800)
                );
            }

            self.wait_ready(&name).await?;
            Ok(pod.clone())
        }
        .await;
        cog_core::ignore_lost!(std::fs::remove_file(&path));
        if result.is_err() {
            pod.remove().await;
        }
        result
    }

    /// 等到两个容器都 ready。**不等到就往下走**的后果是前处理连不上库，而报出来的错
    /// 读起来像这道题的代码坏了。
    async fn wait_ready(&self, name: &str) -> anyhow::Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(PG_READY_DEADLINE_SECS);
        loop {
            let out = self
                .runtime
                .exec(&[
                    "get".into(),
                    "pod".into(),
                    name.into(),
                    "-o".into(),
                    "jsonpath={.status.phase}|{range .status.containerStatuses[*]}{.name}={.ready};{end}"
                        .into(),
                ])
                .await?;
            let line = out.stdout.trim().to_string();
            if line.starts_with("Failed") {
                let why = self
                    .runtime
                    .exec(&[
                        "get".into(),
                        "pod".into(),
                        name.into(),
                        "-o".into(),
                        "jsonpath={.status.containerStatuses[*].state.waiting.reason}".into(),
                    ])
                    .await?;
                anyhow::bail!("pod {name} went to Failed: {}", why.stdout.trim());
            }
            let all_ready = line.contains("postgres=true") && line.contains("app=true");
            if all_ready {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                let why = self
                    .runtime
                    .exec(&["describe".into(), "pod".into(), name.into()])
                    .await?;
                anyhow::bail!(
                    "pod {name} was not ready within {PG_READY_DEADLINE_SECS}s: {}",
                    tail(&why.stdout, 1200)
                );
            }
            tokio::time::sleep(POD_READY_POLL_INTERVAL).await;
        }
    }
}

/// 清单落盘的位置。给 `kubectl apply -f` 一个真文件，而不是往 stdin 里灌——
/// 这条路径的每一次调用都用同一种交付方式，读的时候不必分辨「这一条是管道那条不是」。
fn manifest_path(pod: &str) -> PathBuf {
    std::env::temp_dir().join(format!("cogneva-toolathlon-{pod}.json"))
}

#[async_trait]
impl ToolathlonBackend for PodToolathlonBackend {
    async fn acquire(&self, case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
        validate_case_name(case)?;
        let pod = self.start(case).await?;
        let task_dir = container_task_dir(case);

        // 库就绪：走 TCP 探，**不要**探 unix socket。postgres 官方入口脚本在跑
        // `/docker-entrypoint-initdb.d` 那一段时是 `--listen_addresses=''`，socket 已经可连、
        // TCP 还没开。探 socket 会在导入还没做完时就放行，而前处理正好要读那张还没灌完的表。
        let ready = pod
            .exec(&format!(
                "for i in $(seq 1 {PG_READY_DEADLINE_SECS}); do \
                   {CONTAINER_PG_ISREADY} -h 127.0.0.1 -p 5432 -U {PG_USER} -d {PG_DATABASE} >/dev/null 2>&1 \
                     && exit 0; sleep 1; done; echo 'postgres never accepted a TCP connection' >&2; exit 1"
            ))
            .await?;
        if ready.code != Some(0) {
            pod.remove().await;
            anyhow::bail!(
                "the postgres sidecar of {} never became reachable: {}",
                case.id,
                tail(&ready.stderr, 600)
            );
        }

        let pre = pod
            .exec(&format!(
                "cd {} && {CONTAINER_PYTHON} preprocess/main.py --agent_workspace {CONTAINER_AGENT_WORKSPACE}",
                shq(&task_dir)
            ))
            .await?;
        if pre.code != Some(0) {
            pod.remove().await;
            anyhow::bail!(
                "the task's own preprocess/main.py failed for {} (exit {:?}): {}",
                case.id,
                pre.code,
                tail(&pre.stderr, 800)
            );
        }

        // 工具面在这里建，不在判分那一步：一端是 `task_config.json` 声明的名字，另一端是
        // 镜像里那 25 份配置，两者在这一刻都在手上。失败**不**把这份环境推翻——关工具的
        // 那一次跑照跑，要工具面的那一次到工厂里去读这条因。
        let face = match build_face(&pod, case).await {
            Ok(face) => PodToolFace::Ready(Arc::new(face)),
            Err(e) => PodToolFace::Absent(format!("{e:#}")),
        };

        Ok(Arc::new(ToolathlonPodEnv { pod, face }))
    }

    async fn evaluate(
        &self,
        env: &Arc<dyn CaseEnv>,
        case: &EvalCase,
    ) -> anyhow::Result<ToolathlonReport> {
        validate_case_name(case)?;
        let pod = env
            .as_any()
            .downcast_ref::<ToolathlonPodEnv>()
            .map(|env| env.pod.clone())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "this environment is not the pod backend's own: judging {} against it would \
                     be judging a different task",
                    case.id
                )
            })?;
        let out = pod
            .exec(&format!(
                "cd {} && {CONTAINER_PYTHON} evaluation/main.py \
                 --agent_workspace {CONTAINER_AGENT_WORKSPACE} \
                 --groundtruth_workspace {}",
                shq(&container_task_dir(case)),
                shq(&container_groundtruth_dir(case))
            ))
            .await?;
        Ok(report_from(&out))
    }
}

/// 一道题的 Pod。判分在同一台里跑——换一台判就是在判另一道题。
pub(crate) struct ToolathlonPod {
    runtime: Arc<PodRuntime>,
    name: String,
    /// 这台 Pod 为了让额度装下自己而抬上去之前的那组数。`Some` ＝ 额度是这台
    /// Pod 抬的，它被删掉时要放回去；`None` ＝ 额度没动过（本来就装得下，或者
    /// 命名空间里没有那只配额）。
    raised: std::sync::Mutex<Option<Quota>>,
}

impl ToolathlonPod {
    /// 在 `app` 容器里跑一段 shell。工作目录**显式**切到 `/workspace`，不靠镜像的
    /// `workingDir`——那样这一层的行为会随清单改一处而静默变。
    pub(crate) async fn exec(&self, script: &str) -> anyhow::Result<RunOutcome> {
        let full = format!("cd {CONTAINER_WORK_DIR} && {{\n{script}\n}}");
        self.runtime
            .exec(&[
                "exec".into(),
                self.name.clone(),
                "-c".into(),
                "app".into(),
                "--".into(),
                "/bin/sh".into(),
                "-c".into(),
                full,
            ])
            .await
    }

    /// 建一个目录（幂等）。本地工具把文件都落在这道题的 agent 工作区里，目录不预先存在。
    pub(crate) async fn mkdir(&self, dir: &str) -> anyhow::Result<()> {
        let out = self.exec(&format!("mkdir -p {}", shq(dir))).await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot create {dir} in pod {}: {}",
                self.name,
                out.stderr.trim()
            );
        }
        Ok(())
    }

    /// 把一段字节写进 Pod 的一个文件。
    ///
    /// 载荷走 base64：这些字节是**模型给的代码**，里面有引号、`$`、反引号，任何一层
    /// shell 读懂它们就会就地改写它们。
    pub(crate) async fn write_bytes(&self, path: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let script = format!(
            "mkdir -p $(dirname {path})\n{write}",
            path = shq(path),
            write = crate::eval_toolathlon_local::b64_write_script(path, bytes)
        );
        let out = self.exec(&script).await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot write {path} in pod {}: {}",
                self.name,
                out.stderr.trim()
            );
        }
        Ok(())
    }

    /// 读回一个文件的文本。`Ok(None)` ＝ 这个文件不存在（与「读失败」分开：前者是工具
    /// 的正常答复——「没有这件」——后者才是这一格出事了）。
    pub(crate) async fn read_text(&self, path: &str) -> anyhow::Result<Option<String>> {
        let out = self
            .exec(&format!(
                "if [ -f {p} ]; then cat {p}; else exit 44; fi",
                p = shq(path)
            ))
            .await?;
        match out.code {
            Some(0) => Ok(Some(out.stdout)),
            Some(44) => Ok(None),
            code => anyhow::bail!(
                "cannot read {path} in pod {} (exit {code:?}): {}",
                self.name,
                out.stderr.trim()
            ),
        }
    }

    /// 一台不起真 Pod 的实例，只给纯函数与 argv 的单测用。
    #[cfg(test)]
    pub(crate) fn for_test(name: &str) -> Self {
        Self::for_test_in(name, vec!["kubectl".into()], "cogneva")
    }

    /// 同上，但把 `kubectl` 前缀与命名空间**显式**给出来——对着活 Pod 跑的那几条
    /// `#[ignore]` 用例要的正是这一条：它们走的是真的 `kubectl`（宿主要 `sudo -n`），
    /// 而 `for_test` 的单测不碰集群。
    #[cfg(test)]
    pub(crate) fn for_test_in(name: &str, prefix: Vec<String>, namespace: &str) -> Self {
        Self {
            runtime: Arc::new(PodRuntime::for_test(prefix, namespace)),
            name: name.to_string(),
            raised: std::sync::Mutex::new(None),
        }
    }

    /// 回收。重复调用是空操作——一条 case 失败也要回收。
    async fn remove(&self) {
        // `--wait=false` 之后就返回：这台机器同宿主上还跑着集群，等它真消失没有额外价值，
        // 留着被删的 Pod 反而会让下一次同名 apply 立刻成功（名字已经释放）。
        match self
            .runtime
            .exec(&[
                "delete".into(),
                "pod".into(),
                self.name.clone(),
                "--wait=false".into(),
                "--ignore-not-found".into(),
            ])
            .await
        {
            Ok(out) if out.code == Some(0) => {}
            Ok(out) => tracing::warn!(
                pod = %self.name,
                code = ?out.code,
                stderr = %out.stderr.trim(),
                "cannot delete eval pod"
            ),
            Err(error) => {
                tracing::warn!(pod = %self.name, error = %error, "cannot delete eval pod")
            }
        }
        // 额度放回这台 Pod 来之前那一组。它只是为了这一台 Pod 才抬上去的：不
        // 放回去，一次评测就把命名空间的额度永久放宽，而声明（渲染集投影出来的
        // 那一份）与集群实际执行的差额会一直留着——那正是治理漂移读数要抓的
        // 东西，不该由一次评测制造出来。放不回去不是这一格的失败（Pod 已经删了，
        // 下一次交付会把额度落回投影值），但它是"额度此刻高于声明"的一个来源，
        // 所以要留一条日志。
        let before = self.raised.lock().expect("quota guard").take();
        if let Some(before) = before {
            if let Err(e) = self.runtime.raise_quota(before).await {
                tracing::warn!(
                    pod = %self.name,
                    "cannot put the namespace ceiling back after the eval pod: {e:#}"
                );
            }
        }
    }
}

/// 这道题的工具面**建起来了没有**。
///
/// 两件事分开：环境起来了（这道题能跑）与工具面建起来了（这道题的工具＝上游那一束）。
/// 关工具的那一次跑不需要后者，把它并进前者会让一条与工具无关的诊断因一台 server
/// 起不来而整题没跑成。所以失败留成一条**带原因的缺席**，到真要工具面的那一刻才报。
enum PodToolFace {
    Ready(Arc<TaskTools>),
    Absent(String),
}

/// 一道题的**整张**工具面：镜像里那几台 MCP server ＋ 题面声明的本地工具。
///
/// 两者共处一张面不并成一层：模型看到的是一个工具列表，名字**全局唯一**（上游那侧也是
/// 一个 `MCPToolkit` 加几个本地函数装进同一个函数表）。撞名时与 MCP 那一侧同一条规矩
/// ——先来的留下——并把撞掉的那件记下来。
struct TaskTools {
    mcp: Arc<ToolFace>,
    local: Arc<LocalTools>,
    definitions: Vec<ToolDefinition>,
}

impl TaskTools {
    fn build(mcp: ToolFace, local: LocalTools) -> Self {
        let mut definitions = mcp.definitions.clone();
        for def in local.definitions() {
            if let Some(kept) = mcp.server_of(&def.name) {
                tracing::warn!(
                    tool = %def.name,
                    kept_from = %kept,
                    dropped_from = "local tools",
                    "a local tool shares its name with an MCP tool; the MCP one is kept"
                );
                continue;
            }
            if definitions.iter().any(|d| d.name == def.name) {
                continue;
            }
            definitions.push(def);
        }
        Self {
            mcp: Arc::new(mcp),
            local: Arc::new(local),
            definitions,
        }
    }
}

#[async_trait]
impl ToolExecutor for TaskTools {
    async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        if self.local.handles(name) {
            return self
                .local
                .call(name, &arguments)
                .await
                .map(serde_json::Value::String)
                .map_err(|e| SFError::Agent(format!("the local tool `{name}` failed: {e:#}")));
        }
        self.mcp.execute(name, arguments).await
    }
}

/// 这道题的环境：一台 Pod（库 ＋ app 两个容器）。
pub struct ToolathlonPodEnv {
    pod: Arc<ToolathlonPod>,
    face: PodToolFace,
}

#[async_trait]
impl CaseEnv for ToolathlonPodEnv {
    fn id(&self) -> &str {
        &self.pod.name
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// 这道题的工具面：连上的那几台 MCP server。
    ///
    /// 没连上的那种返回一个**会说话**的执行面（[`NoToolFace`]）而不是 `None`：
    /// `None` 是「这个基准本来就没有环境执行面」，而这里是「这道题的 server 没接上」，
    /// 两者的处置正相反——前者正常，后者该被看见。真正拦住工具面的地方是工厂
    /// （它拿不到 [`PodToolFace::Ready`] 就报那条因），执行面只是最后一道。
    fn executor(&self) -> Option<Arc<dyn ToolExecutor>> {
        let face: Arc<dyn ToolExecutor> = match &self.face {
            PodToolFace::Ready(face) => face.clone(),
            PodToolFace::Absent(_) => Arc::new(NoToolFace),
        };
        Some(face)
    }

    fn exec_seam(&self) -> ExecSeam {
        // 外部程序要跑的话，机器就是**这道题那台 Pod**；今天没接线，按缺席报。
        ExecSeam::Absent("the pod backend hosts no external agent program yet")
    }

    async fn teardown(&self) {
        self.pod.remove().await;
    }
}

/// 一个不提供任何工具的执行面。它存在是为了让「这一列的工具面还没实现」这件事有一个
/// **会说话的**出口，而不是一个空工具面。
struct NoToolFace;

#[async_trait]
impl ToolExecutor for NoToolFace {
    async fn execute(
        &self,
        name: &str,
        _arguments: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        Err(SFError::Validation(format!(
            "`{name}` is not on this benchmark's tool face yet: toolathlon's tools are the MCP \
             servers a task declares, and nothing in this build turns them into tools."
        )))
    }
}

/// 按题面声明的名字，把镜像里那几台 server 起起来、各自列一次工具。
///
/// 一道题没有声明任何 server 时给一张**空**工具面，不是报错：这类题的工具面本来就只有
/// 本地的几件（`needed_local_tools`），把它读成「接不上」会让它永远跑不成。
async fn build_face(pod: &Arc<ToolathlonPod>, case: &EvalCase) -> anyhow::Result<TaskTools> {
    let declared: Vec<String> = serde_json::from_str(
        case.metadata
            .get("needed_mcp_servers")
            .map(String::as_str)
            .unwrap_or("[]"),
    )?;
    let mcp = if declared.is_empty() {
        ToolFace::build(&[])
    } else {
        let configs =
            read_server_configs(&pod.runtime, &pod.name, "app", CONTAINER_MCP_CONFIGS_DIR).await?;
        let servers = connect_declared(
            &pod.runtime,
            &pod.name,
            "app",
            &configs,
            &declared,
            &ServerPaths {
                local_servers: CONTAINER_LOCAL_SERVERS,
                agent_workspace: CONTAINER_AGENT_WORKSPACE,
                task_dir: &container_task_dir(case),
            },
        )
        .await?;
        ToolFace::build(&servers)
    };
    let local_declared: Vec<String> = serde_json::from_str(
        case.metadata
            .get("needed_local_tools")
            .map(String::as_str)
            .unwrap_or("[]"),
    )?;
    Ok(TaskTools::build(
        mcp,
        LocalTools::new(pod.clone(), &local_declared),
    ))
}

/// toolathlon 的工具面：一个 MCP **工具**一件，名字就是 server 自己报的那个。
///
/// 这个口径不是随手定的：上游 `MCPClient.get_tools()` 里 `func_name = mcp_tool.name`，
/// 不加 server 前缀；两台的 server 撞名时 `MCPToolkit.get_tools()` 丢掉后来的那件。
/// 换成「每台 server 一件、名字＝server 名」会让表里那一列**同名不同实**。
pub fn toolathlon_tools() -> Arc<ToolFactory> {
    Arc::new(|_case, env| {
        let own = env
            .as_any()
            .downcast_ref::<ToolathlonPodEnv>()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "this environment is not the toolathlon pod backend's own, so its tool face \
                     would be bound to a machine that is not this task's"
                )
            })?;
        match &own.face {
            PodToolFace::Ready(face) => tools_bound_to(env, &face.definitions),

            PodToolFace::Absent(why) => anyhow::bail!(
                "this task's MCP servers did not come up, so its tool face would be smaller than \
                 the task's and a score would carry this benchmark's name without its meaning: {why}"
            ),
        }
    })
}

/// 截尾。读数的用处是让人看见现场，不是把整份日志搬进判词。
fn tail(raw: &str, n: usize) -> String {
    let s: String = raw.chars().rev().take(n).collect();
    s.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pod_name_is_dns_safe_whatever_the_task_is_called() {
        let name = pod_name("toolathlon-12306-beijing-shanghai-trip-notion-gcal-word");
        assert!(name.len() <= 63, "{name}");
        assert!(name.starts_with("ta-"));
        for c in name.chars() {
            assert!(
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-',
                "{name} has {c}"
            );
        }
        // 上上游哪天给一个带下划线与点的题名：仍然是合法 Pod 名。
        let odd = pod_name("toolathlon-A_b.c/d");
        for c in odd.chars() {
            assert!(
                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-',
                "{odd} has {c}"
            );
        }
        // 同一题两次算出同一个名字（重跑要能覆盖上一台的半成品）……
        assert_eq!(pod_name("toolathlon-x"), pod_name("toolathlon-x"));
        // ……而名字不同、前缀又长到被截断的两题仍分得开。
        let a = pod_name(&format!("toolathlon-{}a", "z".repeat(60)));
        let b = pod_name(&format!("toolathlon-{}b", "z".repeat(60)));
        assert_ne!(a, b);
    }

    /// 一条 `kubectl` 的回话：只看退出码与 stderr。
    fn kubectl_said(code: Option<i32>, stderr: &str) -> RunOutcome {
        RunOutcome {
            stdout: String::new(),
            stderr: stderr.into(),
            code,
        }
    }

    /// 没这只配额与没问出来是两件事：前者是治理关掉的说法，后者说明这一格没有读数。
    #[test]
    fn a_missing_quota_is_told_apart_from_a_lookup_that_failed() {
        assert!(quota_is_absent(&kubectl_said(
            Some(1),
            "Error from server (NotFound): resourcequotas \"x\" not found"
        )));
        assert!(!quota_is_absent(&kubectl_said(
            Some(1),
            "Error from server (Forbidden): resourcequotas \"x\" is forbidden"
        )));
        assert!(!quota_is_absent(&kubectl_said(
            Some(1),
            "Unable to connect to the server: dial tcp 10.0.0.1:6443: i/o timeout"
        )));
        // 被信号打断：没有退出码，它连「apiserver 说了什么」都算不上。
        assert!(!quota_is_absent(&kubectl_said(None, "not found")));
    }

    /// 一只只答一句话的 `kubectl`：脚本由用例给，`-n <namespace>` 落成 `$0`。
    fn kubectl_script(script: &str) -> PodRuntime {
        PodRuntime::for_test(vec!["/bin/sh".into(), "-c".into(), script.into()], "ns")
    }

    /// 403 不是「没有这只配额」：旧代码把它读成 `Ok(None)`，于是这台机器以为没有
    /// 额度要抬，Pod 建不上时也没人知道额度从来没读到过。
    #[tokio::test]
    async fn a_forbidden_quota_lookup_is_an_error_not_an_absent_quota() {
        let runner = kubectl_script(
            "echo 'Error from server (Forbidden): resourcequotas \"x\" is forbidden: User cannot get' >&2; exit 1",
        );
        let error = runner.quota().await.expect_err("403 不是「没有这只配额」");
        assert!(format!("{error:#}").contains("Forbidden"), "{error:#}");
    }

    /// 反例：apiserver 明确答 NotFound 时，`Ok(None)` 是诚实的读法。
    #[tokio::test]
    async fn a_namespace_without_the_quota_is_not_a_failure() {
        let runner = kubectl_script(
            "echo 'Error from server (NotFound): resourcequotas \"x\" not found' >&2; exit 1",
        );
        assert!(runner.quota().await.expect("没这只配额不是错").is_none());
    }

    /// 两维缺一格就是没读成，不许记 0——抬额度那一步会从一个「用量是 0」的假读数
    /// 出发。
    #[tokio::test]
    async fn a_quota_answer_without_both_dimensions_is_not_read_as_zero() {
        let runner = kubectl_script(
            r#"printf '%s' '{"status":{"used":{"limits.cpu":"2"}},"spec":{"hard":{"limits.cpu":"4","limits.memory":"8Gi"}}}'"#,
        );
        let error = runner.quota().await.expect_err("缺一维不是「用量为 0」");
        assert!(format!("{error:#}").contains("limits.memory"), "{error:#}");
    }

    /// 反例：两维都在的配额照常读出来。
    #[tokio::test]
    async fn a_quota_answer_is_read_from_its_limits() {
        let runner = kubectl_script(
            r#"printf '%s' '{"status":{"used":{"limits.cpu":"2","limits.memory":"4Gi"}},"spec":{"hard":{"limits.cpu":"4","limits.memory":"8Gi"}}}'"#,
        );
        let (used, hard) = runner.quota().await.unwrap().expect("有一份读数");
        assert_eq!(used.cpu, 2000);
        assert_eq!(used.memory, 4 * (1u64 << 30));
        assert_eq!(hard.cpu, 4000);
        assert_eq!(hard.memory, 8 * (1u64 << 30));
    }

    #[test]
    fn the_manifest_gives_the_sidecar_its_init_script_by_the_official_mechanism() {
        let m = manifest(
            "ta-x-0",
            "localhost:30500/pack:latest",
            "postgres:15",
            &PodLimits::default(),
        );
        let containers = m["spec"]["containers"].as_array().unwrap();
        assert_eq!(containers.len(), 2);
        // 库那一台：镜像、库名/用户/口令、以及与 compose 同一个挂载点。
        let pg = containers
            .iter()
            .find(|c| c["name"] == "postgres")
            .expect("a postgres container");
        assert_eq!(pg["image"], "postgres:15");
        let env: Vec<&str> = pg["env"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(env.contains(&"POSTGRES_DB"));
        assert_eq!(
            pg["volumeMounts"][0]["mountPath"],
            serde_json::json!(PG_INITDB_DIR)
        );
        // init 脚本由 initContainer 从中转卷搬过去，不是我们自己跑导入。
        let init = &m["spec"]["initContainers"][0];
        assert_eq!(init["image"], "localhost:30500/pack:latest");
        assert!(init["command"][2]
            .as_str()
            .unwrap()
            .contains(INIT_SQL_IN_IMAGE));
        assert_eq!(m["spec"]["volumes"][0]["emptyDir"], serde_json::json!({}));
        // app 那一台：同一个镜像，PGHOST 指向共享网络命名空间里的回环。
        let app = containers.iter().find(|c| c["name"] == "app").unwrap();
        assert_eq!(app["image"], "localhost:30500/pack:latest");
        let host = app["env"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| (e["name"] == "PGHOST").then(|| e["value"].as_str().unwrap()));
        assert_eq!(host, Some("127.0.0.1"));
        // 资源上限从调用方那一组流下来：额度按 limits 求和，这两个数决定这台 Pod 进不进得去。
        assert_eq!(
            app["resources"]["limits"]["cpu"],
            serde_json::json!(DEFAULT_PACK_CPU_LIMIT)
        );
        assert_eq!(
            app["resources"]["limits"]["memory"],
            serde_json::json!(DEFAULT_PACK_MEMORY_LIMIT)
        );
        assert_eq!(
            pg["resources"]["limits"]["memory"],
            serde_json::json!(DEFAULT_PG_MEMORY_LIMIT)
        );
        // 这台 Pod 不跟 API server 说话。
        assert_eq!(
            m["spec"]["automountServiceAccountToken"],
            serde_json::json!(false)
        );
        // 标签落在 NetworkPolicy 收窄的那个键上，且是一个新值——所以不被任何一条选中。
        assert_eq!(
            m["metadata"]["labels"]["app.kubernetes.io/component"],
            "eval-toolathlon"
        );
    }

    #[test]
    fn the_limits_are_the_callers_not_a_literal_in_the_manifest() {
        // 覆盖位必须真的走到清单里：额度紧的时候这两个数要能被改，改不动就白搭。
        let limits = PodLimits {
            pack_cpu: "7".into(),
            pack_memory: "9Gi".into(),
            pg_cpu: "3".into(),
            pg_memory: "2Gi".into(),
        };
        let m = manifest("ta-x-0", "pack", "pg", &limits);
        let containers = m["spec"]["containers"].as_array().unwrap();
        let app = containers.iter().find(|c| c["name"] == "app").unwrap();
        let pg = containers.iter().find(|c| c["name"] == "postgres").unwrap();
        assert_eq!(app["resources"]["limits"]["cpu"], serde_json::json!("7"));
        assert_eq!(
            app["resources"]["limits"]["memory"],
            serde_json::json!("9Gi")
        );
        assert_eq!(pg["resources"]["limits"]["cpu"], serde_json::json!("3"));
        assert_eq!(
            pg["resources"]["limits"]["memory"],
            serde_json::json!("2Gi")
        );
    }

    /// 这台 Pod 要多少额度，从**它自己的清单**算。
    ///
    /// 评测台的 Pod 不在渲染集里，所以命名空间的额度没有替它留位置，建它之前要
    /// 按它占多少把额度抬上去。占多少不能是写下来的一个数：调用方能把
    /// `--pack-cpu` 调大，容器也会变——写死的数在那一刻就错了，而错的方向正好是
    /// 「容得下旧的那台、容不下新的那台」。这里钉的是：数与清单同源。
    #[test]
    fn the_demand_is_read_from_the_manifest_this_module_writes() {
        let defaults =
            pod_demand(&manifest("ta-x-0", "pack", "pg", &PodLimits::default())).unwrap();
        // app 与 postgres 两台的 limits 相加；init 那台比这和小，取大者仍是它。
        assert_eq!(
            defaults,
            Quota {
                cpu: 3000,
                memory: 4 * (1 << 30)
            }
        );

        // 调用方把上限调大，占用量跟着走，不需要谁去改第二个地方。
        let bigger = pod_demand(&manifest(
            "ta-x-0",
            "pack",
            "pg",
            &PodLimits {
                pack_cpu: "7".into(),
                pack_memory: "9Gi".into(),
                pg_cpu: "3".into(),
                pg_memory: "2Gi".into(),
            },
        ))
        .unwrap();
        assert_eq!(
            bigger,
            Quota {
                cpu: 10_000,
                memory: 11 * (1 << 30)
            }
        );

        // init 那台比业务容器大时按 init 算：两者从不并存，取大者才是 kubelet 的记账。
        let mut doc = manifest("ta-x-0", "pack", "pg", &PodLimits::default());
        doc["spec"]["initContainers"][0]["resources"]["limits"]["cpu"] = serde_json::json!("5");
        assert_eq!(pod_demand(&doc).unwrap().cpu, 5000);
        doc["spec"]["containers"][0]["resources"]["limits"]["cpu"] = serde_json::json!("not-a-cpu");
        assert!(
            pod_demand(&doc).is_err(),
            "a malformed pod limit cannot silently become zero demand"
        );
    }

    /// 抬多少：`used + 这台 Pod` 与 `hard` 比，只抬不降。
    ///
    /// 三项都是读数——used 是此刻已经在额度里的人，want 是这台 Pod 的清单，hard
    /// 是集群正在执行的额度。没有一项来自写下来的预算，所以「集群里现在谁在跑」
    /// 变了，抬出来的数跟着变。
    #[test]
    fn the_ceiling_is_widened_to_what_is_running_plus_this_pod() {
        let want = Quota {
            cpu: 3000,
            memory: 4 << 30,
        };

        // 装得下：一个字节都不动——`None` 是"没动过"，不是"抬到 0"。
        let used = Quota {
            cpu: 20_000,
            memory: 40 << 30,
        };
        let hard = Quota {
            cpu: 30_000,
            memory: 50 << 30,
        };
        assert_eq!(widen_needed(used, hard, want), None);

        // 装不下：抬到 used + want，不多抬一分。
        let hard = Quota {
            cpu: 22_000,
            memory: 44 << 30,
        };
        assert_eq!(
            widen_needed(used, hard, want),
            Some(Quota {
                cpu: 23_000,
                memory: 44 << 30
            }),
        );

        // 只抬缺的那一维：CPU 有余、内存不够时，CPU 留在原处。
        let hard = Quota {
            cpu: 30_000,
            memory: 41 << 30,
        };
        assert_eq!(
            widen_needed(used, hard, want),
            Some(Quota {
                cpu: 30_000,
                memory: 44 << 30
            }),
        );

        // 已经比抬完还宽（上一次交付或上一次抬过）：不为"对齐"把它降下来。
        let hard = Quota {
            cpu: 60_000,
            memory: 80 << 30,
        };
        assert_eq!(widen_needed(used, hard, want), None);
    }

    #[test]
    fn pod_limits_must_be_positive_quantities() {
        assert!(validate_pod_limits(&PodLimits::default()).is_ok());
        assert!(validate_pod_limits(&PodLimits {
            pack_cpu: "0".into(),
            ..PodLimits::default()
        })
        .is_err());
        assert!(validate_pod_limits(&PodLimits {
            pack_memory: "not-a-size".into(),
            ..PodLimits::default()
        })
        .is_err());
    }

    #[test]
    fn case_names_must_be_plain_path_segments() {
        let mut case = EvalCase {
            id: "case-1".into(),
            name: "task-1".into(),
            input: serde_json::json!({}),
            expected_output: None,
            expected_tools: None,
            tags: Vec::new(),
            metrics: Vec::new(),
            metadata: std::collections::HashMap::new(),
        };
        assert!(validate_case_name(&case).is_ok());
        case.name = "../escape".into();
        assert!(validate_case_name(&case).is_err());
        case.name = "task with leading space ".into();
        assert!(validate_case_name(&case).is_err());
    }

    #[test]
    fn quantities_round_trip_through_the_two_unit_spellings() {
        assert_eq!(cpu_millis("3"), Some(3000));
        assert_eq!(cpu_millis("250m"), Some(250));
        assert_eq!(cpu_millis("0.5"), Some(500));
        assert_eq!(cpu_millis("NaN"), None);
        assert_eq!(cpu_millis("-1"), None);
        assert_eq!(cpu_millis("1e30"), None);
        assert_eq!(cpu_text(23_000), "23000m");
        assert_eq!(mem_bytes("4Gi"), Some(4 << 30));
        assert_eq!(mem_bytes("512Mi"), Some(512 << 20));
        assert_eq!(mem_bytes("NaNGi"), None);
        assert_eq!(mem_bytes("-1Gi"), None);
        assert_eq!(mem_bytes("1e30Gi"), None);
        assert_eq!(mem_bytes("1024"), Some(1024));
        assert_eq!(mem_bytes("1T"), Some(1_000_000_000_000));
        assert_eq!(mem_bytes("1Pi"), Some(1 << 50));
        assert_eq!(mem_bytes("1e9"), Some(1_000_000_000));
        assert_eq!(mem_bytes("1.5"), Some(2));
        assert_eq!(mem_text(4 << 30), "4294967296");
    }

    #[test]
    fn checks_are_read_by_their_shape_not_by_the_word_pass() {
        let stdout = "=== Check 1 ===\n  [PASS] Travel_Plan.docx exists\n  \
                      [FAIL] Title 'X': got 'Y'\n\nOverall: 1/2 checks passed\nPASS\n";
        let checks = parse_checks(stdout);
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].name, "Travel_Plan.docx exists");
        assert!(checks[0].passed);
        assert_eq!(checks[1].name, "Title 'X'");
        assert!(!checks[1].passed);
        // 散文里的 `Overall: 1/2 checks passed` 与末行的 `PASS` 都不是一条检查。
        assert!(!checks.iter().any(|c| c.name.contains("Overall")));
    }

    #[test]
    fn a_grader_that_did_not_run_to_a_verdict_keeps_its_exit_code() {
        // 没有退出码（被信号打断）时不许读成 0：0 在判词那一侧是「全过」。
        let out = RunOutcome {
            stdout: String::new(),
            stderr: "killed".into(),
            code: None,
        };
        let report = report_from(&out);
        assert_ne!(report.exit_code, 0);
        assert!(report.raw.contains("killed"));
    }

    /// 能读命名空间**不等于**能建 Pod。假 kubectl 对前者答得像模像样、对后者答 `no`，
    /// 探针必须说「不能」——它接下来要做的恰恰是建 Pod。旧探针在这里会返回真，
    /// 于是这一列不进缺席声明，480 例逐格撞 403，报表把它们记成「跑错了」。
    #[cfg(unix)]
    #[tokio::test]
    async fn a_namespace_read_does_not_stand_in_for_permission_to_create_pods() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, answer: &str| {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!(
                    "#!/bin/sh\n\
                     case \"$*\" in\n\
                     *\"auth can-i create pods\"*) echo {answer}; exit 0;;\n\
                     *\"get namespace\"*) echo namespace/probe; exit 0;;\n\
                     esac\n\
                     exit 1\n"
                ),
            )
            .expect("write fake kubectl");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod fake kubectl");
            vec![path.to_string_lossy().into_owned()]
        };

        let refused = write("kubectl-no", "no");
        assert!(
            !probe(&refused, "cogneva").await,
            "读得到命名空间不等于建得出 Pod"
        );

        // 对照：同一个假二进制答 `yes` 时探针必须过，否则上面那句只是「探针永远说不」。
        let granted = write("kubectl-yes", "yes");
        assert!(probe(&granted, "cogneva").await);
    }
}
