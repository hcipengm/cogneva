//! GitOps 拉取端。
//!
//! 每个集群各跑一个（含主集群），周期 poll 中央仓库 release 分支：
//!
//! ```text
//! poll 中央仓库 → 发现新 HEAD
//!   → 找 HEAD 上的 promote/* tag，读 tag message（level / change_id）
//!   → 台账幂等：本集群已处理过该 change 则跳过
//!   → L0（l0_config）：提取变化的配置输入，按目标 rev 现场渲染交付清单
//!       config/** → 渲染出的 ConfigMap → kubectl apply；若变化的段里有
//!       「进程启动时读一次」的段（见 cog_core::config_sections），再滚动挂载该
//!       configmap 的工作负载——热更新只覆盖一部分段，剩下的段只有重启才生效
//!       prompts/** → 重建 prompts configmap → kubectl apply（hot_reload 热更新）
//!   → L1（l1_rollout）：拉取镜像（推送端已 push 到外部仓库或集群内
//!       registry，拉取端只产出引用，绝不本地构建）→ 金丝雀发布
//!       set image + rollout pause（新副本先起，旧副本不动）
//!       → 看护（readiness + restart count + 可选 metrics URL 阈值比对）
//!       → 通过：rollout resume 全量；异常：rollout undo 回滚 + 熔断计数
//!   → 全程写本集群台账（cluster 字段区分集群）
//! ```
//!
//! 每个集群的晋级节奏、看护、回滚、熔断都是本地决策——一个集群
//! 金丝雀失败只影响自己，不影响其他集群。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::mainline_deployer::FATAL_WAITING_REASONS;
use crate::GitOpsConfig;
use cog_core::declared_wall::Step;
use cog_core::{
    PromotionLedger, PromotionRecord, PromotionStatus, SFError, SFResult,
    COUNTER_SEMANTICS_CUMULATIVE, COUNTER_SEMANTICS_MARKER,
};
use tracing::{debug, info, warn};

/// 一行 `restartCount ready waitingReason` 的判定：`Some(理由)` 即这一行算病。
///
/// 判死的那组词读的是滚动侧同一份声明 [`FATAL_WAITING_REASONS`]，镜像拉取失败
/// **不在**其中。这里曾经另抄一份五词的清单，把 `ErrImagePull` 与
/// `ImagePullBackOff` 也判死——滚动侧早就把这两个词单独收成一组并写明理由：拉取
/// 失败可能只是 registry 此刻在重启，判死就会 undo 掉一份完好的版本（线上实测过
/// 一次）。持续拉不到镜像不会因此被放过：宽限期一过 `ready` 仍不是 `true`，第二条
/// 会判败，而 `line` 里带着等待原因，病名不会丢。
///
/// 抽成纯函数是为了能判：这条判据读的是词表与软硬两个界，三者都要在没有集群的
/// 时候能钉住。
fn canary_pod_verdict(line: &str, allow_pending: bool) -> Option<String> {
    let mut parts = line.split_whitespace();
    let Some(restarts) = parts.next().and_then(|v| v.parse::<u32>().ok()) else {
        return Some(format!(
            "pod restart count unreadable during canary: {line}"
        ));
    };
    let ready = parts.next().unwrap_or("false");
    let waiting_reason = parts.next().unwrap_or("");
    if FATAL_WAITING_REASONS.contains(&waiting_reason) {
        return Some(format!(
            "pod in fatal waiting state {waiting_reason} during canary: {line}"
        ));
    }
    if ready != "true" && !allow_pending {
        return Some(format!("pod not ready during canary: {line}"));
    }
    // 金丝雀新副本 restart > 0 说明新代码崩过。
    if restarts > 1 {
        return Some(format!(
            "pod restarting during canary ({restarts} restarts)"
        ));
    }
    None
}

/// 金丝雀的宽限期：新副本刚被 set image 时还在 `ContainerCreating`，这段
/// not-ready 属正常，过了才算病。
///
/// 下面是「九十秒与看护期四分之一里较大的那个」，上面是看护期的四分之三。
/// 那个上界不是凑数：宽限期一旦覆盖整个看护期，`allow_pending` 就永远是 true，
/// 金丝雀这条腿一次 readiness 判断都不做——只剩等待态词表与重启次数还活着，
/// 而 `ImagePullBackOff` 不在词表里（它属于「registry 此刻不服务」，不属于
/// 「这个版本坏」），于是永远拉不到镜像的版本会一路绿灯。默认的 600 秒算出
/// 150 秒，与上界不冲突；只有把 `COGNEVA_GITOPS_CANARY_WATCH_SECS` 调到 120 秒
/// 以内才会碰到它。
fn canary_grace(watch_secs: u64) -> Duration {
    let floor = std::cmp::max(90, watch_secs / 4);
    let ceiling = (watch_secs * 3) / 4;
    Duration::from_secs(std::cmp::min(floor, ceiling))
}

/// 金丝雀的第一步：把滚动节奏收成「新副本先起、旧副本不动」。
///
/// 动词必须是 kubectl 真有的那个。`change` 不在它的命令表里（`kubectl change`
/// 回的是 `unknown command`），写下它的时候 CLI 会把这个词当插件名去找，然后
/// 以「flags cannot be placed before plugin name: -n」拒掉前面那个命名空间——
/// 于是这一步在第一条命令上就失败，每一次候选都在同一处记失败，集群上却什么
/// 都没发生。失败信息里只有插件规则那一句，读起来像参数顺序之争，不像动词写错。
///
/// 抽出来是为了让动词能被断言：真集群里它是一次静默的全军覆没，没有一条读数
/// 会说"这一列根本没下发过"。
fn canary_strategy_patch_args<'a>(namespace: &'a str, deployment: &'a str) -> Vec<&'a str> {
    vec![
        "-n",
        namespace,
        "patch",
        "deployment",
        deployment,
        "--type",
        "merge",
        "-p",
        r#"{"spec":{"strategy":{"rollingUpdate":{"maxSurge":1,"maxUnavailable":0}}}}"#,
    ]
}

/// Rule name for this process's own alert: a canary metric gate spent a whole
/// watch without a reading, for a reason that traffic does not explain.
///
/// It must not collide with a configured rule name: the alert table is shared,
/// and a consumer that reads a name as its own adopts and resolves rows it did
/// not raise.
pub const CANARY_GATE_BLIND_RULE: &str = "canary_metric_gate_blind";

/// 这一行归哪个面：灰度判据读不到它要读的那条读数，要动的人是部署流水线——
/// 要么让读数被采到，要么改灰度按什么判。
const CANARY_GATE_BLIND_FACE: &str = "CI/构建/部署";

/// The gates a canary rolls on. One list: the coverage summary, the blindness
/// verdict and the alert rows all read it, so a gate cannot be added to one
/// and forgotten in the others.
const CANARY_GATES: [&str; 2] = ["latency", "error-rate"];

/// Pseudo-gate for a watch that never formed a single window: neither gate ran
/// at all, so there is no per-gate verdict to report. Named so it can carry its
/// own alert row instead of hiding inside one of the real gates.
const WHOLE_WATCH_GATE: &str = "watch";

/// Label carrying the cluster a puller's outcome belongs to. Every cluster runs
/// its own puller against its own checkout of the release branch, and the metric
/// store is shared, so without the name one cluster's poll outcome would be read
/// as the other's.
pub const CLUSTER_LABEL: &str = "cluster";

use crate::rollout_cadence::ROLLOUT_POLL as ROLLOUT_POLL_INTERVAL;

/// 等全量滚动时「读数变了」这条证据通道的名字。
///
/// 一个名字，两处读者：等待方在读数变化时记一拍，判停方（
/// [`cog_core::declared_wall::wait_for_settled`]）按同一个名字问「多久没动」。
/// 名字分叉＝两边各说各的，判据永远不响。
const ROLLOUT_PROGRESS_CHANNEL: &str = "gitops-rollout";

/// 一次待处理的晋级（从 release 分支 HEAD + promote tag 解析出来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotionCandidate {
    pub change_id: String,
    pub level: String,
    pub commit: String,
    pub eval_summary: Option<cog_core::EvalReport>,
}

/// 解析 promote tag 的 message。
///
/// 逐行 `key=value`：`change_id` / `level` 外，判词取两处 ——
/// 新版写的 `eval_verdict=<token>` 优先，缺则**回退**解析 `eval=` 的历史散文前导词。
/// `eval=` 的散文面保留（给人看），判定不读它。两处都没有判词 ⇒ `None`（不拦）。
pub fn parse_tag_message(
    message: &str,
) -> (Option<String>, Option<String>, Option<cog_core::EvalReport>) {
    let mut change_id = None;
    let mut level = None;
    let mut eval_verdict: Option<cog_core::EvalVerdict> = None;
    let mut eval_prose: Option<String> = None;
    for line in message.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "change_id" => change_id = Some(v.trim().to_string()),
                "level" => level = Some(v.trim().to_string()),
                "eval_verdict" => eval_verdict = cog_core::EvalVerdict::from_tag_value(v),
                "eval" => {
                    let v = v.trim();
                    if !v.is_empty() && v != "none" {
                        eval_prose = Some(v.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let verdict = eval_verdict.or_else(|| {
        eval_prose
            .as_deref()
            .and_then(cog_core::EvalVerdict::from_tag_value)
    });
    let eval_summary = verdict.map(|verdict| cog_core::EvalReport {
        verdict,
        summary: eval_prose.unwrap_or_else(|| verdict.as_token().to_string()),
    });
    (change_id, level, eval_summary)
}

pub struct GitOpsPuller {
    config: GitOpsConfig,
    ledger: Arc<dyn PromotionLedger>,
    /// 本集群标识（台账 cluster 字段）。
    cluster: String,
    /// 可选 metrics 抓取地址（配置了才做指标阈值比对看护）。
    metrics_url: Option<String>,
    /// Optional persistent alert surface: a verdict about a gate that could not
    /// read needs a successor. Without it the verdict lives only in the ledger
    /// and the log, and a verdict that reaches nothing but a log reads exactly
    /// like nobody being told.
    alert_sink: Option<Arc<dyn cog_core::PersistentAlertSink>>,
    /// Optional metric store: where each poll's outcome is published so a puller
    /// that fails every round stops looking like a cluster with nothing to pull.
    /// Without it the failure reaches only the log, which dies with the pod and
    /// answers no question about how long it has been happening.
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
}

/// `kubectl get replicasets -o json` 的结果里，本部署名下是否有一个
/// ReplicaSet 的指定容器带着指定镜像。
///
/// 判据按「属于哪个 Deployment」这一条 ownerReference 走，不按名字前缀：
/// `cogneva` 与 `cogneva-evolution` 的 ReplicaSet 同在一个命名空间，前缀
/// 相同而归属不同，按前缀判会把另一个部署的历史读成本部署的。读不懂的
/// JSON 一律判 false——读不出来时退回原来的行为，而不是凭一次解析失败
/// 把候选提前结案。
fn rs_history_holds_image(
    raw: &str,
    deployment: &str,
    container: &str,
    wanted_image: &str,
) -> bool {
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(raw) else {
        return false;
    };
    let Some(items) = doc.get("items").and_then(|v| v.as_array()) else {
        return false;
    };
    items.iter().any(|rs| {
        let owned = rs
            .get("metadata")
            .and_then(|m| m.get("ownerReferences"))
            .and_then(|o| o.as_array())
            .map(|owners| {
                owners.iter().any(|o| {
                    o.get("kind").and_then(|k| k.as_str()) == Some("Deployment")
                        && o.get("name").and_then(|n| n.as_str()) == Some(deployment)
                })
            })
            .unwrap_or(false);
        if !owned {
            return false;
        }
        rs.get("spec")
            .and_then(|s| s.get("template"))
            .and_then(|t| t.get("spec"))
            .and_then(|s| s.get("containers"))
            .and_then(|c| c.as_array())
            .map(|containers| {
                containers.iter().any(|c| {
                    c.get("name").and_then(|n| n.as_str()) == Some(container)
                        && c.get("image").and_then(|i| i.as_str()) == Some(wanted_image)
                })
            })
            .unwrap_or(false)
    })
}

/// 这一行存下来时的标签。把面写在这里而不是散在调用点：读表的人问「该谁动」只看这一份，
/// 少写一格的那一行就成了无主，而它照样 firing。
fn blindness_labels(cluster: &str, gate: &str, cause: &str, ticks: u32) -> serde_json::Value {
    serde_json::json!({
        "cluster": cluster,
        "gate": gate,
        "cause": cause,
        "ticks": ticks,
        cog_core::contract::alerts::ALERT_FACE_LABEL: CANARY_GATE_BLIND_FACE,
    })
}

impl GitOpsPuller {
    pub fn new(config: GitOpsConfig, ledger: Arc<dyn PromotionLedger>, cluster: String) -> Self {
        Self {
            config,
            ledger,
            cluster,
            metrics_url: None,
            alert_sink: None,
            metrics: None,
        }
    }

    pub fn with_metrics_url(mut self, url: Option<String>) -> Self {
        self.metrics_url = url;
        self
    }

    pub fn with_metrics(mut self, metrics: Option<Arc<dyn cog_core::MetricsBackend>>) -> Self {
        self.metrics = metrics;
        self
    }

    pub fn with_alert_sink(mut self, sink: Option<Arc<dyn cog_core::PersistentAlertSink>>) -> Self {
        self.alert_sink = sink;
        self
    }

    /// 判的是它还在不在产出，不是它跑了多久。`git clone` 冷拉一个仓库可以安静地忙
    /// 很久，而一份卡死的拉取与它在那条按秒的界眼里是同一个读数。
    async fn run(&self, program: &str, args: &[&str], dir: Option<&Path>) -> SFResult<String> {
        let cmdline = format!("{} {}", program, args.join(" "));
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args).kill_on_drop(true);
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        let output = match cog_core::progress::run_child_watched(cmd, &cmdline).await {
            Ok(cog_core::progress::ChildOutcome::Exited(output)) => output,
            Err(e) => return Err(SFError::IO(format!("failed to run {program}: {e}"))),
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!("{cmdline} failed: {stderr}")));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    fn work_dir(&self) -> PathBuf {
        PathBuf::from(&self.config.work_dir)
    }

    /// 确保本地有 release 分支的最新 checkout，返回远端 HEAD commit。
    /// release 分支尚不存在（首次晋级前）时返回空串——调用方按"无候选"
    /// 处理，不把正常空窗期刷成 warn 日志。
    async fn sync_repo(&self) -> SFResult<String> {
        let dir = self.work_dir();
        if !dir.join(".git").exists() {
            let probe = self
                .run(
                    "git",
                    &[
                        "ls-remote",
                        "--heads",
                        &self.config.repo_url,
                        &self.config.branch,
                    ],
                    None,
                )
                .await?;
            if probe.is_empty() {
                return Ok(String::new());
            }
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|e| SFError::IO(format!("create work_dir: {e}")))?;
            self.run(
                "git",
                &[
                    "clone",
                    "--branch",
                    &self.config.branch,
                    "--single-branch",
                    &self.config.repo_url,
                    ".",
                ],
                Some(&dir),
            )
            .await?;
        } else {
            self.run("git", &["fetch", "origin", &self.config.branch], Some(&dir))
                .await?;
            self.run(
                "git",
                &["reset", "--hard", &format!("origin/{}", self.config.branch)],
                Some(&dir),
            )
            .await?;
        }
        // tag 也要拉（promote tag 带 level 元数据）。
        self.run("git", &["fetch", "--tags", "--force"], Some(&dir))
            .await?;
        self.run("git", &["rev-parse", "HEAD"], Some(&dir)).await
    }

    /// 从 HEAD 上的 promote tag 解析晋级候选；无 tag 返回 None。
    pub async fn candidate_at_head(&self) -> SFResult<Option<PromotionCandidate>> {
        let dir = self.work_dir();
        let head = self.run("git", &["rev-parse", "HEAD"], Some(&dir)).await?;
        let tags = self
            .run("git", &["tag", "--points-at", &head], Some(&dir))
            .await?;
        let Some(tag) = tags
            .lines()
            .find(|t| t.starts_with(crate::promotion_tag::PROMOTE_GIT_TAG_PREFIX))
        else {
            return Ok(None);
        };
        let message = self
            .run(
                "git",
                &["tag", "-l", "--format=%(contents)", tag],
                Some(&dir),
            )
            .await?;
        let (change_id, level, eval_summary) = parse_tag_message(&message);
        match (change_id, level) {
            (Some(change_id), Some(level)) => Ok(Some(PromotionCandidate {
                change_id,
                level,
                commit: head,
                eval_summary,
            })),
            _ => {
                warn!(tag = %tag, "promote tag missing change_id/level metadata; skipping");
                Ok(None)
            }
        }
    }

    /// 幂等：本集群是否已处理过该 change。RolledBack 也算已处理——
    /// 已回滚的 change 绝不能被下个 poll 周期重复金丝雀（会反复打挂
    /// 集群）；Failed 不在列，瞬时失败允许下轮重试。
    async fn already_processed(&self, change_id: &str) -> SFResult<bool> {
        // 按 change 取，不按时间取（`for_change` 的理由）：同一个候选被重试几十
        // 次之后，它成功过的那条会被挤出按时间的窗口，判据于是随重试次数漂移。
        let rows = self
            .ledger
            .for_change(
                &self.cluster,
                change_id,
                &[
                    PromotionStatus::Promoted,
                    PromotionStatus::Pending,
                    PromotionStatus::AwaitingApproval,
                    PromotionStatus::RolledBack,
                ],
                1,
            )
            .await?;
        Ok(rows.iter().any(|r| {
            matches!(
                r.status,
                PromotionStatus::Promoted
                    | PromotionStatus::Pending
                    | PromotionStatus::AwaitingApproval
                    | PromotionStatus::RolledBack
            )
        }))
    }

    /// Pending 尾巴自愈。上一个 puller 进程在金丝雀中途被自家滚动
    /// 替换时，台账停在 Pending：新 puller 的 already_processed 把它
    /// 当"已处理"跳过，候选永远不会终结。这里对超过看护+滚动窗口
    /// （另一个活着的 puller 一定已完结）的 Pending 做幂等收尾：
    /// L0 补做 apply（幂等）；L1 镜像已是目标则按 rollout 现状补记
    /// Promoted 或回滚，镜像还是旧版则清理并记 RolledBack。
    /// 返回 true 表示本候选已终结，本周期不再处理。
    async fn reconcile_pending(&self, candidate: &PromotionCandidate) -> SFResult<bool> {
        let recent = self
            .ledger
            .for_change(
                &self.cluster,
                &candidate.change_id,
                &[PromotionStatus::Pending],
                1,
            )
            .await?;
        let Some(rec) = recent.iter().find(|r| r.status == PromotionStatus::Pending) else {
            return Ok(false);
        };
        // 并发护栏：另一副本里活着的 puller 可能正在跑这条金丝雀，
        // 看护+滚动窗口内绝不插手。
        let age = (chrono::Utc::now() - rec.updated_at).num_seconds().max(0) as u64;
        let guard = self.config.canary_watch_secs + crate::config::CANARY_PAUSE_GRACE_SECS;
        if age < guard {
            return Ok(false);
        }
        info!(
            change_id = %candidate.change_id,
            cluster = %self.cluster,
            age_secs = age,
            "Reconciling orphaned Pending promotion"
        );

        if candidate.level == "l0_config" {
            let note = self.apply_config(candidate).await?;
            self.ledger
                .update_status(
                    &rec.id,
                    PromotionStatus::Promoted,
                    &format!("finalized after puller restart: {note}"),
                )
                .await?;
            return Ok(true);
        }

        let d = self.config.deployment.clone();
        let n = self.config.namespace.clone();
        let k = self.config.kubectl_bin.clone();

        // L1 源码模式：镜像构建昂贵，标 Failed 让下轮 poll 完整重试。
        if self.config.registry.is_none() {
            // 但 pause 必须在这里清掉：paused 的部署不会为新模板建 Pod，
            // 重试把镜像重新 set 一遍也滚不起来，而 Failed 不再进
            // already_processed、这条 Pending 已经被收尾，于是没有任何一方
            // 会再回来 resume——部署就停在 pause 上，下一轮重试同样空转。
            // 走到这里 age 已越过看护窗口，pause 只可能是死掉的写者留下的。
            if cog_core::logged_default!(self.deployment_paused().await, false) {
                let _ = self
                    .run(
                        &k,
                        &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                        None,
                    )
                    .await;
            }
            self.ledger
                .update_status(
                    &rec.id,
                    PromotionStatus::Failed,
                    "puller restarted mid-canary; retry next poll",
                )
                .await?;
            return Ok(true);
        }

        let expected = self.obtain_image(candidate).await?;
        let current = self.current_deployment_image().await?;
        if current == expected {
            // 金丝雀换完镜像、还没轮到 resume 写者就死了：pause 留在部署上。这一支
            // 若照原样记 Promoted，台账说这条候选已落地，部署却停在 pause 上——而
            // paused 的部署不为任何新模板建 Pod，下一条主线镜像 set 上去也滚不动，
            // 于是主线每一轮都被读成「没落地」再倒回去（2026-11-01 现场）。先把它
            // 放下来，再问 rollout 现状：放下来之后 `rollout status` 问的才是「Pod
            // 到底起没起来」，而不是被 pause 挡住的半句话。
            let was_paused = cog_core::logged_default!(self.deployment_paused().await, false);
            if was_paused {
                let _ = self
                    .run(
                        &k,
                        &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                        None,
                    )
                    .await;
            }
            // 问一次状态，不按钟问。`rollout status --timeout 20s` 把「等了二十秒」
            // 当成了判词：puller 重启后的那一进程里，二十秒可能只是慢镜拉取，滚动
            // 还在往前走，而失败就被读成 undo。现在只有两种读法能结束这一行：
            // 完成，或者平台自己声明失败（`ProgressDeadlineExceeded`、坏镜像/坏挂载）。
            // 还在滚就原样留 Pending，下一轮 poll 回来看——不写台账，于是没有重试风暴。
            match self.rollout_step().await {
                Ok(Step::Done(_)) => {
                    // 台账这一行要让人看出「这条是补收尾的」，不是一次完整的金丝雀：
                    // 暂停是死掉的写者留下的，本轮把它解开了。
                    let reason = if was_paused {
                        "finalized after puller restart: rollout already complete; \
                         resumed the pause the dead canary left behind"
                    } else {
                        "finalized after puller restart: rollout already complete"
                    };
                    self.ledger
                        .update_status(&rec.id, PromotionStatus::Promoted, reason)
                        .await?;
                }
                Ok(Step::Failed(why)) => {
                    // 平台给出了失败的直接证据：回滚。
                    // resume 先于 undo（paused 部署 undo 会被 kubectl 拒绝）。
                    warn!(why = %why, "orphaned canary failed on direct evidence; rolling back");
                    let _ = self
                        .run(
                            &k,
                            &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                            None,
                        )
                        .await;
                    let _ = self
                        .run(
                            &k,
                            &["-n", &n, "rollout", "undo", &format!("deployment/{d}")],
                            None,
                        )
                        .await;
                    self.ledger
                        .update_status(
                            &rec.id,
                            PromotionStatus::RolledBack,
                            &format!("orphaned canary rolled back after puller restart: {why}"),
                        )
                        .await?;
                }
                Ok(Step::Moving(state)) => {
                    // 还在滚：这不是失败的证据，只是「还没完」。留 Pending 下一轮再看，
                    // 此刻 undo 会杀掉一个可能马上完成的滚动。
                    info!(
                        state = %state,
                        "orphaned canary is still rolling; leaving the row pending for the next poll"
                    );
                }
                Err(e) => {
                    // 读不出来不是「滚动失败」：这一眼没看清，下一轮再读。
                    warn!(error = %e, "orphaned canary state unreadable; leaving the row pending");
                }
            }
        } else if cog_core::logged_default!(self.deployment_paused().await, false) {
            // 镜像不是目标且部署仍 paused：金丝雀未落地或已被 undo，
            // 是 puller 中途死亡留下的现场——resume 先于 undo（paused
            // 部署 undo 会被 kubectl 拒绝）清理。
            let _ = self
                .run(
                    &k,
                    &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                    None,
                )
                .await;
            let _ = self
                .run(
                    &k,
                    &["-n", &n, "rollout", "undo", &format!("deployment/{d}")],
                    None,
                )
                .await;
            self.ledger
                .update_status(
                    &rec.id,
                    PromotionStatus::RolledBack,
                    "orphaned canary cleaned up after puller restart",
                )
                .await?;
        } else {
            // 镜像不是目标且部署未 paused：晋级之后又有新的滚动（正常
            // 换版/人工处置），世界已向前——绝不能 undo（会把合法的新
            // 部署回退掉），只把台账尾巴终结掉。
            self.ledger
                .update_status(
                    &rec.id,
                    PromotionStatus::RolledBack,
                    "superseded by a newer rollout after puller restart",
                )
                .await?;
        }
        Ok(true)
    }

    /// 部署是否处于 rollout pause 状态（金丝雀中途死亡的现场特征）。
    async fn deployment_paused(&self) -> SFResult<bool> {
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "deployment",
                    &self.config.deployment,
                    "-o",
                    "jsonpath={.spec.paused}",
                ],
                None,
            )
            .await?;
        Ok(out.trim() == "true")
    }

    /// 全量滚动的现状，一次短查询：完成 / 平台声明失败 / 还在走。
    ///
    /// 短查询（相对 `rollout status` 长等）不怕 puller 所在旧副本被杀——每次调用
    /// 都是独立命令。失败那一支读的是 `Progressing` 条件里的 `ProgressDeadlineExceeded`：
    /// 那是**部署自己**申报的期望工期被越过、且状态不再推进，是平台给出的判词，
    /// 不是我们替它挑的一个数。还在走的那一支把原始读数带回给等待方，读数变了
    /// 才算动过。
    async fn rollout_step(&self) -> SFResult<Step<String>> {
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "deployment",
                    &self.config.deployment,
                    "-o",
                    "jsonpath={.metadata.generation} {.status.observedGeneration} {.spec.replicas} {.status.updatedReplicas} {.status.readyReplicas} {.status.conditions[?(@.type==\"Progressing\")].reason}",
                ],
                None,
            )
            .await?;
        let parts: Vec<&str> = out.split_whitespace().collect();
        if parts.len() < 5 {
            return Ok(Step::Moving(out.trim().to_string()));
        }
        let parsed = (|| -> Option<(u64, u64, u32, u32, u32)> {
            Some((
                parts[0].parse().ok()?,
                parts[1].parse().ok()?,
                parts[2].parse().ok()?,
                parts[3].parse().ok()?,
                parts[4].parse().ok()?,
            ))
        })();
        let Some((gen, obs, spec, updated, ready)) = parsed else {
            return Ok(Step::Moving(out.trim().to_string()));
        };
        if cog_core::declared_wall::generation_reaches(gen, obs) && updated == spec && ready == spec
        {
            return Ok(Step::Done(out.trim().to_string()));
        }
        // 判词只对控制器处理过的那一代作数：`apply` 之后的第一眼可能还带着上一代
        // 留下的 `ProgressDeadlineExceeded`。词表取自控制律那一侧，这一格按空格分列。
        if cog_core::declared_wall::generation_reaches(gen, obs)
            && parts.get(5) == Some(&cog_core::declared_wall::PROGRESS_DEADLINE_EXCEEDED)
        {
            return Ok(Step::Failed(format!(
                "deployment {} reports Progressing=False (ProgressDeadlineExceeded): {}",
                self.config.deployment,
                out.trim()
            )));
        }
        Ok(Step::Moving(out.trim().to_string()))
    }

    /// 全量滚动是否完成：observedGeneration 追上 generation 且更新后
    /// 副本数与就绪副本数都达到期望。
    async fn rollout_complete(&self) -> SFResult<bool> {
        Ok(matches!(self.rollout_step().await?, Step::Done(_)))
    }

    /// 当前部署在跑的容器镜像。
    async fn current_deployment_image(&self) -> SFResult<String> {
        let query = crate::deployment_image::container_image_query(&self.config.container);
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "deployment",
                    &self.config.deployment,
                    "-o",
                    &query,
                ],
                None,
            )
            .await?;
        crate::deployment_image::container_image(
            &out,
            &self.config.deployment,
            &self.config.container,
        )
    }

    /// 候选镜像是否曾经在这个部署上跑过、并已被别的镜像取代。
    ///
    /// 只看 ReplicaSet 历史：当前模板已经不是这个镜像，而本部署名下的某个
    /// ReplicaSet 带着它。历史被 `revisionHistoryLimit` 截断时读不到，那种
    /// 情形退回原来的行为（当成尚未应用）。
    async fn image_was_superseded(&self, image: &str) -> SFResult<bool> {
        if self.current_deployment_image().await? == image {
            // 已经在对的镜像上：这不是「被取代」，交给 reconcile/正常收尾那条路。
            return Ok(false);
        }
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "replicasets",
                    "-o",
                    "json",
                ],
                None,
            )
            .await?;
        Ok(rs_history_holds_image(
            &out,
            &self.config.deployment,
            &self.config.container,
            image,
        ))
    }

    /// 发布本轮 poll 的结局：成功写 0、失败写 1，每次尝试都写一行。
    ///
    /// 轮询失败原先只写日志，而日志随 Pod 消失，也答不出「这样多久了」。循环的
    /// beat 在每轮拍首盖章、不管 poll 是否返回，所以循环活着这件事有读数、而
    /// 「活着但每轮都失败」没有——一个够不着 release 分支的拉取端和一个无事可拉
    /// 的集群，在所有读数上同形，集群就这样静默地不再收到任何期望状态。
    async fn report_poll_outcome(&self, failed: bool) {
        let Some(ref metrics) = self.metrics else {
            return;
        };
        let labels = HashMap::from([(CLUSTER_LABEL.to_string(), self.cluster.clone())]);
        if let Err(e) = metrics
            .record_gauge(
                cog_core::metric_names::GITOPS_PULL_FAILED,
                if failed { 1.0 } else { 0.0 },
                labels,
            )
            .await
        {
            warn!(error = %e, cluster = %self.cluster, "gitops poll outcome emit failed");
        }
    }

    /// 一轮拉取。返回是否有新晋级被处理，并把这一轮的结局写进读数。
    ///
    /// 结局写在这个薄壳里、而不是调用方（循环体）里，是为了让「每次尝试都写」
    /// 按构造成立：一个进程只要调了它，无论走哪条内部路径都会留下一行。写在
    /// [`Self::poll_attempt`] 内部则不行——那里有多处提前返回，失败的那条路恰好
    /// 排在最前面，把写点排在它们之后就会被门控掉，于是「每轮都失败」和「无事
    /// 可拉」在读数上重新同形。壳把整个尝试收成一个返回点，内部怎么折都折不掉它。
    pub async fn poll_once(&self) -> SFResult<bool> {
        let result = self.poll_attempt().await;
        self.report_poll_outcome(result.is_err()).await;
        result
    }

    /// 一轮拉取的本体：fetch、找 promote tag、apply 或金丝雀。返回是否有新晋级被处理。
    async fn poll_attempt(&self) -> SFResult<bool> {
        let head = self.sync_repo().await?;
        if head.is_empty() {
            // release 分支尚未建立（首次晋级前的正常空窗期）。
            return Ok(false);
        }
        let Some(candidate) = self.candidate_at_head().await? else {
            return Ok(false);
        };
        if self.already_processed(&candidate.change_id).await? {
            // Pending 尾巴自愈：上一个 puller 进程可能在金丝雀中途被自家
            // 滚动替换，台账停在 Pending 永远不会终结（2026-08-07 双集群
            // 实测）。超过看护+滚动窗口的 Pending 记录做幂等 reconcile。
            if self.reconcile_pending(&candidate).await? {
                return Ok(true);
            }
            info!(change_id = %candidate.change_id, cluster = %self.cluster, "Promotion already processed by this cluster");
            return Ok(false);
        }

        // 金丝雀的第一步就是改策略、换镜像：这台部署这会儿要是在滚别的版本，
        // 两个写者会互相顶掉，而且换手时新旧两个 Pod 同时挂在准入账上，候选 Pod
        // 会被额度拒掉（2026-11-01 实测：主线滚 surge Pod 还没就绪时金丝雀换了
        // 镜像，旧 Pod 还没从准入账上退掉，候选 Pod 被 FailedCreate 拒了 11 次，
        // 主线那一版也被换成了候选）。等它滚完再来：这一轮什么都不做，候选留在
        // release 分支上，下一轮 poll 重新拉——**不写台账**，于是候选不会被记成
        // 一次失败再去重试。
        //
        // 停在这里的每一轮都留一条 warn：这一次拦住的是候选，不是"没有候选"，
        // 两种空转在日志上必须分得开。
        if candidate.level != "l0_config" && !self.rollout_complete().await? {
            warn!(
                change_id = %candidate.change_id,
                cluster = %self.cluster,
                deployment = %self.config.deployment,
                "the deployment is still rolling another revision; not starting a canary on \
                 top of it, retrying next poll"
            );
            return Ok(false);
        }

        info!(
            change_id = %candidate.change_id,
            level = %candidate.level,
            cluster = %self.cluster,
            "New promotion candidate pulled"
        );

        let record_id = self
            .record(
                &candidate,
                PromotionStatus::Pending,
                "pulled from release branch",
            )
            .await?;

        let result = if candidate.level == "l0_config" {
            self.apply_config(&candidate).await
        } else {
            self.canary_rollout(&candidate).await
        };

        match result {
            Ok(note) => {
                self.ledger
                    .update_status(&record_id, PromotionStatus::Promoted, &note)
                    .await?;
                info!(change_id = %candidate.change_id, cluster = %self.cluster, "Promotion applied: {note}");
            }
            Err(e) => {
                // canary_rollout 内部区分回滚与执行失败；这里统一记失败，
                // 回滚情形已在 canary 内部把状态改成 RolledBack。
                let recent = self.ledger.recent(1).await?;
                let already_marked = recent
                    .first()
                    .map(|r| r.id == record_id && r.status == PromotionStatus::RolledBack)
                    .unwrap_or(false);
                if !already_marked {
                    self.ledger
                        .update_status(&record_id, PromotionStatus::Failed, &e.to_string())
                        .await?;
                }
                warn!(change_id = %candidate.change_id, cluster = %self.cluster, error = %e, "Promotion failed");
                return Err(e);
            }
        }
        Ok(true)
    }

    /// 目标 rev 的交付清单现场渲染。返回渲染出的 profile 目录里每份 YAML 的正文。
    ///
    /// 渲染输入来自该 rev 的 `config/`、`prompts/` 与 `deploy/scripts`，渲染器是平台
    /// 代码（默认当前进程的 `render-manifests`，可用 `renderer_bin` 指定）。仓库
    /// 里不再有可读的静态清单副本，所以任何 L0 配置应用都必须现场渲染。
    async fn render_release_at(&self, rev: &str) -> SFResult<Vec<String>> {
        let dir = self.work_dir();
        let profile = self
            .config
            .manifest_dir
            .trim_end_matches('/')
            .strip_prefix("deploy/rendered/")
            .filter(|name| !name.is_empty() && !name.contains('/'))
            .ok_or_else(|| {
                SFError::Config(format!(
                    "gitops manifest_dir {:?} is not deploy/rendered/<profile>",
                    self.config.manifest_dir
                ))
            })?
            .to_string();
        let work = tempfile::tempdir()
            .map_err(|e| SFError::IO(format!("create render scratch dir: {e}")))?;
        let work_s = work.path().to_string_lossy().into_owned();
        let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
        let extract = format!(
            "git archive --format=tar {} config prompts deploy/scripts | tar -x -C {}",
            quote(rev),
            quote(&work_s)
        );
        self.run("bash", &["-c", &extract], Some(&dir)).await?;
        let script = work
            .path()
            .join(crate::mainline_deployer::RENDER_DEPLOY_SCRIPT_REL);
        if !script.is_file() {
            return Err(SFError::Config(format!(
                "{rev} has no render-deploy script to render the delivery tree"
            )));
        }
        let renderer = if self.config.renderer_bin.trim().is_empty() {
            std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "cogneva".to_string())
        } else {
            self.config.renderer_bin.trim().to_string()
        };
        let image = if self.config.manifest_image.trim().is_empty() {
            self.current_deployment_image().await?
        } else {
            self.config.manifest_image.trim().to_string()
        };
        if image.trim().is_empty() {
            return Err(SFError::Config(
                "no manifest image reading for target-rev render".into(),
            ));
        }
        let rendered = work
            .path()
            .join(crate::mainline_deployer::RENDERED_OUT_SUBDIR);
        let image_env = format!("COGNEVA_IMAGE={image}");
        let bin_env = format!("COGNEVA_BIN={renderer}");
        let rendered_s = rendered.to_string_lossy().into_owned();
        let script_s = script.to_string_lossy().into_owned();
        self.run(
            "env",
            &[
                &image_env,
                &bin_env,
                "COGNEVA_RENDER_OFFLINE=1",
                "COGNEVA_KUBECTL=false",
                "COGNEVA_READY_SERVERS=3",
                "bash",
                &script_s,
                "--out",
                &rendered_s,
            ],
            Some(&work.path().join("deploy")),
        )
        .await?;
        let out = rendered.join(&profile);
        let entries = std::fs::read_dir(&out)
            .map_err(|e| SFError::Config(format!("render produced no {profile}: {e}")))?;
        let mut docs = Vec::new();
        for entry in entries {
            let path = entry
                .map_err(|e| SFError::IO(format!("read {}: {e}", out.display())))?
                .path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") || !path.is_file() {
                continue;
            }
            docs.push(
                std::fs::read_to_string(&path)
                    .map_err(|e| SFError::IO(format!("read {}: {e}", path.display())))?,
            );
        }
        if docs.is_empty() {
            return Err(SFError::Config(format!(
                "target-rev render at {rev} produced no YAML in {profile}"
            )));
        }
        docs.sort();
        Ok(docs)
    }

    /// L0：提取 commit 中变化的配置文件并热应用；配置来自目标 rev 现场渲染。
    async fn apply_config(&self, candidate: &PromotionCandidate) -> SFResult<String> {
        let dir = self.work_dir();
        let changed = self
            .run(
                "git",
                &["diff", "--name-only", "HEAD~1", "HEAD"],
                Some(&dir),
            )
            .await?;

        let mut applied = Vec::new();
        let mut prompts_touched = false;
        let mut restart_sections: Vec<String> = Vec::new();
        let config_changed = changed.lines().any(|file| file.starts_with("config/"));
        for file in changed.lines() {
            if file.starts_with("prompts/") {
                prompts_touched = true;
            }
        }
        if config_changed {
            let rendered = self.render_release_at("HEAD").await?;
            let mut new_config = serde_json::Value::Null;
            for content in &rendered {
                let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(content) else {
                    continue;
                };
                if doc.get("kind").and_then(|v| v.as_str()) != Some("ConfigMap") {
                    continue;
                }
                let name = doc
                    .get("metadata")
                    .and_then(|m| m.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if name == cog_core::topology::CONFIG_CONFIGMAP {
                    new_config = config_document(content);
                }
                let text = serde_yaml::to_string(&doc)
                    .map_err(|e| SFError::Config(format!("render ConfigMap serialize: {e}")))?;
                self.kubectl_apply_stdin(&text).await?;
                applied.push(format!("rendered ConfigMap/{name}"));
            }
            if applied.is_empty() {
                return Err(SFError::Validation(format!(
                    "L0 commit {} changed config/ but the target-rev render carried no ConfigMap",
                    candidate.commit
                )));
            }
            let previous = self
                .run("git", &["show", "HEAD~1:config/cogneva.json"], Some(&dir))
                .await
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .unwrap_or(serde_json::Value::Null);
            restart_sections = cog_core::config_sections::sections_needing_restart_on_change(
                &previous,
                &new_config,
            );
        }

        if prompts_touched {
            applied.push(self.rebuild_prompts_configmap().await?);
        }

        // Applying the ConfigMap only moves the file the pods mount. The reload
        // path re-applies a handful of sections to a running process and stays
        // silent about the rest, so a section it does not cover is delivered,
        // reported as applied, and inert until the pod restarts. The workloads
        // that mount it are rolled here for exactly those sections.
        if !restart_sections.is_empty() {
            let rolled = self.roll_config_consumers().await?;
            applied.push(format!(
                "rolled {} for sections that only take effect at startup: {}",
                rolled.join(", "),
                restart_sections.join(", ")
            ));
        }

        if applied.is_empty() {
            return Err(SFError::Validation(format!(
                "L0 commit {} 未触及任何配置路径",
                candidate.commit
            )));
        }
        Ok(format!("config applied: {}", applied.join(", ")))
    }

    /// Roll every workload that mounts the config ConfigMap.
    ///
    /// The set is read from the manifests at the commit being applied rather
    /// than listed here: a workload that starts mounting the config has to be
    /// rolled without anyone remembering to add it, and a hand-written list
    /// fails by silently skipping the new one. No mount at all is an error
    /// rather than a no-op — the ConfigMap has already been applied by then, so
    /// reporting success would leave a cluster whose file and processes disagree
    /// while the record says the change landed.
    ///
    /// The resource word is part of that reading: the manifest says which kind
    /// this object is, and the patch addresses that kind.
    async fn roll_config_consumers(&self) -> SFResult<Vec<String>> {
        let rendered = self.render_release_at("HEAD").await?;
        let mut rolled = Vec::new();
        for text in &rendered {
            for (resource, name) in mounters_of_config(text)? {
                if rolled.contains(&name) {
                    continue;
                }
                let stamp = cog_core::config_sections::restart_stamp();
                let body = cog_core::config_sections::restart_patch_body(&stamp);
                // The noun is the kind the manifest declares. Writing a fixed
                // one here decides the object by a name the reader never
                // checked: the manifest that says StatefulSet gets "deployments
                // <name> not found" at best, and a Deployment that happens to
                // share the name at worst.
                self.run(
                    &self.config.kubectl_bin.clone(),
                    &[
                        "-n",
                        &self.config.namespace.clone(),
                        "patch",
                        resource,
                        &name,
                        "--type",
                        "merge",
                        "-p",
                        &body,
                    ],
                    None,
                )
                .await?;
                rolled.push(name);
            }
        }

        if rolled.is_empty() {
            return Err(SFError::Validation(
                "配置里有只有重启才生效的段，但没有任何工作负载挂载该 configmap——\
                 configmap 已应用、进程仍在用旧值，滚动没发生"
                    .to_string(),
            ));
        }
        Ok(rolled)
    }

    /// prompts/ 全量重建 cogneva-prompts configmap（挂载进主 Pod，
    /// hot_reload watcher 捕捉 configmap 交换热更新）。
    async fn rebuild_prompts_configmap(&self) -> SFResult<String> {
        let dir = self.work_dir();
        let staging = dir.join(".prompts-staging");
        cog_core::ignore_lost!(tokio::fs::remove_dir_all(&staging).await);
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| SFError::IO(format!("create prompts staging: {e}")))?;
        let listed = self
            .run(
                "git",
                &["ls-tree", "-r", "--name-only", "HEAD", "prompts/"],
                Some(&dir),
            )
            .await?;
        let mut count = 0usize;
        for rel in listed.lines() {
            let content = self
                .run("git", &["show", &format!("HEAD:{rel}")], Some(&dir))
                .await?;
            let dest = staging.join(rel.trim_start_matches("prompts/"));
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| SFError::IO(format!("create prompts subdir: {e}")))?;
            }
            tokio::fs::write(&dest, content)
                .await
                .map_err(|e| SFError::IO(format!("write prompts staging: {e}")))?;
            count += 1;
        }
        let create = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "create",
                    "configmap",
                    cog_core::topology::PROMPTS_CONFIGMAP,
                    &format!("--from-file={}", staging.display()),
                    "--dry-run=client",
                    "-o",
                    "yaml",
                ],
                None,
            )
            .await?;
        let applied = self.kubectl_apply_stdin(&create).await;
        cog_core::ignore_lost!(tokio::fs::remove_dir_all(&staging).await);
        applied?;
        Ok(format!("prompts/ configmap rebuilt ({count} files)"))
    }

    /// 走**服务端** apply。这里落的两个对象都是 ConfigMap，其中
    /// 渲染产出的 `cogneva-json` ConfigMap 装的是整套告警规则与仪表盘，体积
    /// 随规则增长；客户端 apply 会把整个对象再写进 `kubectl.kubernetes.io/last-applied-configuration`
    /// 注解，而注解有 262144 字节（256 KiB）硬上限——越过之后这个 ConfigMap 变动的
    /// 每一次交付都会失败，规则更新静默停在旧版。服务端 apply 不写那条注解。
    async fn kubectl_apply_stdin(&self, yaml: &str) -> SFResult<()> {
        let mut cmd = tokio::process::Command::new(&self.config.kubectl_bin);
        cmd.args(["apply", "-f", "-", "--server-side", "--force-conflicts"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| SFError::IO(format!("spawn kubectl apply: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(yaml.as_bytes())
                .await
                .map_err(|e| SFError::IO(format!("write kubectl stdin: {e}")))?;
        }
        let output = child
            .wait_with_output()
            .await
            .map_err(|e| SFError::IO(format!("kubectl apply: {e}")))?;
        if !output.status.success() {
            return Err(SFError::IO(format!(
                "kubectl apply failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(())
    }

    /// L1：金丝雀发布。pause → 看护 → resume / undo。
    async fn canary_rollout(&self, candidate: &PromotionCandidate) -> SFResult<String> {
        let image = self.obtain_image(candidate).await?;
        // 已经在这里跑过、又被更新的版本换下去的镜像，不是「还没应用」，是
        // 「应用过了」。拉取端跑在被滚动的那个部署里：它每金丝雀成功一次，
        // 判官自己就被新副本换掉，而换下去的那个镜像仍留在 ReplicaSet 历史里。
        // 此后再有任何一方（主线部署器）滚出更新的版本，这条候选在台账里只要
        // 还停在 Failed/Pending，下一轮 poll 就会把它读成「尚未应用」，把部署
        // 倒回旧镜像——一次正常的推进被当成一次待办晋级，部署在两个版本之间
        // 来回，而每一轮都由一个把自身换掉的金丝雀收尾。判据只问一件事：
        // 当前模板不是这个镜像，而这个部署的某个 ReplicaSet 带着它。
        if self.image_was_superseded(&image).await? {
            warn!(
                image = %image,
                "the candidate image already ran here and a newer revision replaced it; \
                 recording the promotion instead of rolling the deployment back"
            );
            return Ok(format!(
                "already ran here and was superseded by a newer revision; \
                 deployment left alone ({image})"
            ));
        }
        let d = &self.config.deployment;
        let c = &self.config.container;
        let n = self.config.namespace.clone();
        let k = self.config.kubectl_bin.clone();

        // 金丝雀节奏：maxSurge=1,maxUnavailable=0 → 新副本先起、旧副本不动。
        self.run(&k, &canary_strategy_patch_args(&n, d), None)
            .await?;
        // 换镜像之前记下本部署已在跑的副本。此后新出现的副本才是候选，
        // 看护要观测的是它。拿不到这份名单就整轮关掉指标闸门（readiness 与
        // restart 仍在看），而不是把新旧混作一组自比自。
        let pre_rollout = match self.pre_rollout_pods().await {
            Some(set) => Some(set),
            None => {
                warn!("could not list pre-rollout pods; canary metrics gate disabled");
                None
            }
        };
        self.run(
            &k,
            &[
                "-n",
                &n,
                "set",
                "image",
                &format!("deployment/{d}"),
                &format!("{c}={image}"),
            ],
            None,
        )
        .await?;
        // 起第一个新副本后立即暂停，进入看护。"already paused" 容忍：
        // 上一个 puller 在金丝雀中途死亡会留下 paused 部署（孤儿现场），
        // 此时本次金丝雀就是恢复路径，不能因为 pause 报错卡死重试循环
        // （2026-08-07 cluster-2 实测）。
        if let Err(e) = self
            .run(
                &k,
                &["-n", &n, "rollout", "pause", &format!("deployment/{d}")],
                None,
            )
            .await
        {
            if !e.to_string().contains("already paused") {
                return Err(e);
            }
            info!("deployment already paused (orphaned canary scene); continuing");
        }

        let watch = self.watch_canary(pre_rollout.as_ref()).await;
        match watch {
            Ok(coverage) => {
                if let Err(e) = self
                    .run(
                        &k,
                        &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                        None,
                    )
                    .await
                {
                    if !e.to_string().contains("is not paused") {
                        return Err(e);
                    }
                }
                // 等全量滚动完成。不用 `rollout status --timeout`：puller
                // 跑在被滚动的部署里，长连接命令会随旧副本被杀而失败，
                // 把成功的滚动误判成失败进而 undo 掉好版本。也不按钟收尾——
                // 只有「完成」与「平台声明失败」两种读法能结束这一段：
                // 读回来的读数变了就是还在动，过了申报的墙只留一行字。
                // puller 中途被杀则台账留 Pending，由 reconcile_pending 收尾。
                // 声明的看护时长就是这里的墙：从前它被抬到 300 秒，而配置面
                // 与另一处（`canary_watch_secs + CANARY_PAUSE_GRACE_SECS`）读的是
                // 声明值——同一个字段两处两个数。
                let declared = Duration::from_secs(self.config.canary_watch_secs);
                let rolled_out = cog_core::declared_wall::wait_for_settled(
                    declared,
                    "the full rollout after the canary",
                    ROLLOUT_PROGRESS_CHANNEL,
                    ROLLOUT_POLL_INTERVAL,
                    || async { self.rollout_step().await.map_err(|e| e.to_string()) },
                )
                .await;
                if let Err(why) = rolled_out {
                    // 看护通过但全量滚动失败（新副本后续拉不到镜像/不起、平台
                    // 宣布 ProgressDeadlineExceeded，或静默越过了实测界）：
                    // 与看护失败同等处理——回滚 + RolledBack。否则候选记
                    // Failed 下轮 poll 会反复金丝雀（重试风暴），部署也
                    // 停在坏镜像上（2026-08-07 cluster-2 实测）。
                    // resume 先于 undo（paused 部署 undo 会被 kubectl 拒绝）。
                    let e = SFError::Agent(why);
                    warn!(error = %e, "rollout after canary failed; rolling back");
                    let _ = self
                        .run(
                            &k,
                            &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                            None,
                        )
                        .await;
                    let _ = self
                        .run(
                            &k,
                            &["-n", &n, "rollout", "undo", &format!("deployment/{d}")],
                            None,
                        )
                        .await;
                    self.mark_rolled_back(candidate, &format!("rollout after canary: {e}"))
                        .await;
                    return Err(e);
                }
                // 镜像换了但 prompts configmap 不重建的话，挂载的旧
                // prompts 会遮蔽新镜像里的更新——本提交触及 prompts/
                // 时随金丝雀成功一并重建。
                // 放行的话里必须带上这轮判据的覆盖情况：只写「canary passed」，
                // 读台账的人会把它读成「延迟与错误率都验过了」，而取不到数时
                // 那条闸门整轮都在放行，结论长得一模一样。
                let mut note = format!("canary passed; {}; rolled out {image}", coverage.summary());
                if self.commit_touches("prompts/").await? {
                    note.push_str(&format!("; {}", self.rebuild_prompts_configmap().await?));
                }
                Ok(note)
            }
            Err(e) => {
                warn!(error = %e, "canary watch failed; rolling back");
                // resume 必须先于 undo：kubectl 拒绝对 paused 部署 undo
                // （"you cannot rollback a paused deployment"），先 undo 会
                // 静默失败、resume 后反而把坏镜像全量滚出（2026-08-07
                // cluster-2 实测）。未 pause 时 resume 报错忽略即可。
                let _ = self
                    .run(
                        &k,
                        &["-n", &n, "rollout", "resume", &format!("deployment/{d}")],
                        None,
                    )
                    .await;
                let _ = self
                    .run(
                        &k,
                        &["-n", &n, "rollout", "undo", &format!("deployment/{d}")],
                        None,
                    )
                    .await;
                self.mark_rolled_back(candidate, &format!("canary regression: {e}"))
                    .await;
                Err(e)
            }
        }
    }

    /// 回滚情形台账记 RolledBack（poll_once 会识别不再改 Failed，
    /// already_processed 也会挡住后续重试）。
    async fn mark_rolled_back(&self, candidate: &PromotionCandidate, reason: &str) {
        if let Ok(recent) = self.ledger.recent(1).await {
            if let Some(rec) = recent.first() {
                if rec.change_id == candidate.change_id && rec.cluster == self.cluster {
                    let _ = self
                        .ledger
                        .update_status(&rec.id, PromotionStatus::RolledBack, reason)
                        .await;
                }
            }
        }
    }

    /// 本 commit 是否触及指定前缀路径。
    async fn commit_touches(&self, prefix: &str) -> SFResult<bool> {
        let changed = self
            .run(
                "git",
                &["diff", "--name-only", "HEAD~1", "HEAD"],
                Some(&self.work_dir()),
            )
            .await?;
        Ok(changed.lines().any(|f| f.starts_with(prefix)))
    }

    /// 镜像获取：拉取端永远只产出引用、不构建镜像（主应用 Pod 非特权也无法
    /// 构建）。外部 registry 配置存在时引用外部仓库；缺省引用集群内
    /// registry——节点 kubelet 经 localhost NodePort pull（containerd 对
    /// localhost 默认 http 免 TLS；每个节点的 NodePort 都通，多节点天然
    /// 分发），镜像由推送端 buildah push 就位，pull 秒级。
    async fn obtain_image(&self, candidate: &PromotionCandidate) -> SFResult<String> {
        // 推送端用同一个函数给镜像命名；这里自己拼一遍，改名那一天拉取的就是
        // 一个没人推过的名字，而读数是「这个 change 还没有镜像」。
        let tag = crate::promotion_tag::promote_image_tag(&candidate.change_id);
        // 集群内形态只回声明值：NodePort 由部署面给出（`clusterRegistry.nodePort`），
        // 代码里没有默认值可退——猜一个端口拉到的是一条永远不 Ready 的引用。
        let endpoint = match &self.config.registry {
            Some(registry) if !registry.trim().is_empty() => {
                registry.trim().trim_end_matches('/').to_string()
            }
            _ => crate::registry_endpoint::declared_local().ok_or_else(|| {
                SFError::Config(
                    "没有声明节点侧 registry 端点（COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY）：\
                     镜像引用要用的 NodePort 由部署面给出，代码不拼"
                        .into(),
                )
            })?,
        };
        Ok(format!("{endpoint}/{tag}"))
    }

    /// 金丝雀看护：watch 期内周期性检查新副本 readiness 与 restart
    /// count；配置了 metrics_url 时另做阈值比对。任何异常立即返回 Err。
    ///
    /// 返回值是这一轮**实际拿到了什么**。取不到数不是通过：整轮什么都没测到的
    /// 放行必须和「测了、没回归」在结论上分得开，否则一条长期失效的判据会无声
    /// 无息地一直放行。
    async fn watch_canary(&self, pre_rollout: Option<&HashSet<String>>) -> SFResult<GateCoverage> {
        let watch_secs = self.config.canary_watch_secs;
        let interval = std::cmp::max(watch_secs / 20, 5);
        let mut coverage = GateCoverage::default();
        if self.metrics_url.is_none() {
            coverage.metrics_off = Some("no metrics endpoint configured");
        } else if pre_rollout.is_none() {
            coverage.metrics_off = Some("pre-rollout pod list unavailable");
        }
        let started = std::time::Instant::now();
        let deadline = started + Duration::from_secs(watch_secs);
        // 宽限期：金丝雀刚 set image 时新副本还在 ContainerCreating，
        // not-ready 属正常；宽限过后仍不 ready 才算异常。
        let grace = canary_grace(watch_secs);
        // 参考点两侧同拍取，且装在同一个值里：只重取一侧就会让两侧的起算点分开，
        // 两个分位数描述的时间长度随即差一个数量级（旧副本已跑一整天、候选才几分
        // 钟），而这个差会静默地把闸门推宽或推窄。
        let mut window: Option<CanaryWindow> = None;

        while std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            self.check_pods_healthy(started.elapsed() < grace).await?;
            coverage.pod_checks += 1;
            let Some(pre) = pre_rollout else {
                continue;
            };
            let Ok((old_ips, new_ips)) = self.canary_pod_groups(pre).await else {
                continue;
            };
            // 两侧都要抓得到才是同一拍的两个参考点。新副本还在拉镜像时新组为空，
            // 旧副本被换掉时旧组为空——任一侧缺席这一拍就不起算，也绝不拿旧读数
            // 顶替，否则两侧的起算点会错开。
            let (Some(old_now), Some(new_now)) = (
                self.scrape_side(&old_ips).await,
                self.scrape_side(&new_ips).await,
            ) else {
                continue;
            };
            match &window {
                Some(w) if w.holds(&old_now, &new_now) => {
                    self.compare_metrics(w, &old_now, &new_now, &mut coverage)?;
                }
                Some(_) => {
                    // 观测对象或正文语义变过：两点不再是一段连续历史，整窗重取。
                    coverage.window_resets += 1;
                    window = Some(CanaryWindow {
                        old: old_now,
                        new: new_now,
                    });
                }
                None => {
                    window = Some(CanaryWindow {
                        old: old_now,
                        new: new_now,
                    });
                }
            }
        }
        coverage.no_window = coverage.metrics_off.is_none() && window.is_none();
        let summary = coverage.summary();
        // 有判据整轮没拿到读数时按 warn 记：这是需要有人看一眼的形态，不是常态。
        if CANARY_GATES.iter().all(|g| coverage.measured(g)) {
            info!(cluster = %self.cluster, "{summary}");
        } else {
            warn!(cluster = %self.cluster, "{summary}");
        }
        self.publish_gate_blindness(&coverage).await;
        Ok(coverage)
    }

    /// Turn "this gate read nothing all watch, for a reason traffic does not
    /// explain" into a persistent alert row, and let the first watch that reads
    /// the gate resolve that same row.
    ///
    /// The condition is latched in the alert surface rather than in this
    /// process: the puller runs inside the deployment it rolls, so the roll a
    /// blind gate let through is the very event that restarts this process. An
    /// in-process streak counter would be reset by the event it exists to span.
    ///
    /// Both gates are driven on every watch, the readable one as a resolution.
    /// Only then does "blind last time, fine now" clear the row instead of
    /// leaving it for the next reader to guess about.
    async fn publish_gate_blindness(&self, coverage: &GateCoverage) {
        let blind = coverage.blind_gates();
        for gate in CANARY_GATES.iter().copied().chain([WHOLE_WATCH_GATE]) {
            let (firing, cause, ticks, message) = match blind.iter().find(|b| b.gate == gate) {
                Some(entry) => (
                    true,
                    entry.cause.label(),
                    entry.ticks,
                    entry.message(coverage.pod_checks),
                ),
                // Read this watch, or merely idle: resolve this gate's row.
                None => (
                    false,
                    "readable",
                    0,
                    format!("canary {gate} gate reads again; condition cleared"),
                ),
            };
            if firing {
                warn!(cluster = %self.cluster, gate, "{}", message);
            }
            let Some(ref sink) = self.alert_sink else {
                continue;
            };
            let draft = self.blindness_draft(gate, cause, ticks, message);
            if let Err(e) = sink.set_persistent_alert(firing, &draft).await {
                warn!(error = %e, gate, firing, "canary gate blindness not persisted");
            }
        }
    }

    fn blindness_draft(
        &self,
        gate: &str,
        cause: &str,
        ticks: u32,
        message: String,
    ) -> cog_core::PersistentAlertDraft {
        cog_core::PersistentAlertDraft {
            rule: CANARY_GATE_BLIND_RULE.into(),
            // One row per gate: resolving one gate cannot clear another's fault.
            dedup_key: format!("{CANARY_GATE_BLIND_RULE}:{gate}"),
            severity: "warning".into(),
            message,
            labels: blindness_labels(&self.cluster, gate, cause, ticks),
        }
    }

    /// 抓取一组副本，连同「刮的是谁、正文声明什么语义」一起记下。
    ///
    /// 单有一份读数不够：要判断两次读数是不是同一段连续历史，就必须知道各自
    /// 观测的是哪一组副本、正文声明的又是哪一套语义。
    async fn scrape_side(&self, ips: &[String]) -> Option<SideRead> {
        let (signals, semantics, hist) = self.scrape_group(ips).await?;
        // 排序后拼接：这里问的是「还是同一组副本吗」，与 kubectl 两次返回它们的
        // 先后无关。不排序的话，名单顺序抖一下就是一个假的 window_resets，读的人
        // 会去追一次并不存在的副本更替。
        let mut pods: Vec<&str> = ips.iter().map(String::as_str).collect();
        pods.sort_unstable();
        Some(SideRead {
            pods: pods.join(","),
            semantics,
            signals,
            hist,
        })
    }

    /// k8s 信号：deployment 任一 pod 处于非 Ready/重启次数上升即异常。
    /// `allow_pending` 为宽限期标志：true 时容忍 not-ready（容器还在拉起），
    /// 但无自救可能的等待态（镜像引用非法、挂载/配置错误、反复崩溃）无论是否在
    /// 宽限期都立即异常。判死的那组词与滚动侧是同一份声明，不在这里另抄。
    async fn check_pods_healthy(&self, allow_pending: bool) -> SFResult<()> {
        // Pod 标签是 app.kubernetes.io/name=<deployment>；此前误用 app=<deployment>
        // 匹配零个 Pod，看护空转通过（2026-08-07 双集群实测）。
        // kubectl 失败（API 抖动/凭证问题）必须向上传播走回滚，
        // 不能吞成空输出当"零 Pod"（2026-08-07 cluster-2 实测）。
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "pods",
                    "-l",
                    &format!("{}={}", cog_core::topology::LABEL_NAME, self.config.deployment),
                    "-o",
                    // 行分隔必须是 {"\n"} 双引号转义形式——单引号里放真实
                    // 换行符 kubectl jsonpath 直接解析失败（unterminated
                    // quoted string），旧代码靠吞错误空转掩盖了它。
                    "jsonpath={range .items[*]}{.status.containerStatuses[0].restartCount}{' '}{.status.containerStatuses[0].ready}{' '}{.status.containerStatuses[0].state.waiting.reason}{\"\\n\"}{end}",
                ],
                None,
            )
            .await?;
        if out.trim().is_empty() {
            // 零 Pod 不是"健康"——选择器失效或副本被删光都不能空转通过。
            return Err(SFError::Agent(
                "no pods found for canary watch (selector/deployment mismatch?)".into(),
            ));
        }
        for line in out.lines() {
            if let Some(why) = canary_pod_verdict(line, allow_pending) {
                return Err(SFError::Agent(why));
            }
        }
        Ok(())
    }

    /// 抓取一个 metrics 地址（可选）。返回正文里的原始计数、它声明的语义，
    /// 以及延迟直方图的累积桶。
    async fn scrape_metrics_at(
        &self,
        url: &str,
    ) -> SFResult<Option<(CanarySignals, CounterSemantics, HistogramSnapshot)>> {
        let body = self
            .run(
                "curl",
                &["-sf", "--speed-limit", "1", "--speed-time", "10", url],
                None,
            )
            .await?;
        Ok(Some(parse_prometheus_signals(&body)))
    }

    /// 抓取一组副本并合成一个读数。
    ///
    /// 只在同一版本的副本之间合成：它们是同一个进程模型的多个实例，合成出的
    /// 是这一版的整体画像。跨版本（新旧副本）合成是另一回事，那正是判据要
    /// 分开比的东西，绝不在这里做。
    ///
    /// 组内任一副本抓不到就返回 `None`——半个组的读数不是这一版的读数，
    /// 拿它下结论等于拿不完整的证据判版本好坏。
    async fn scrape_group(
        &self,
        ips: &[String],
    ) -> Option<(CanarySignals, CounterSemantics, HistogramSnapshot)> {
        let base = self.metrics_url.as_deref()?;
        if ips.is_empty() {
            return None;
        }
        let mut total = CanarySignals {
            errors: 0.0,
            requests: 0.0,
        };
        let mut histograms = HistogramSnapshot::default();
        let mut semantics: Option<CounterSemantics> = None;
        for ip in ips {
            let url = metrics_url_for_pod(base, ip)?;
            let Ok(Some((signals, s, hist))) = self.scrape_metrics_at(&url).await else {
                warn!(pod_ip = %ip, "canary metrics scrape failed; skipping this group");
                return None;
            };
            match semantics {
                Some(prev) if prev != s => {
                    warn!(
                        pod_ip = %ip,
                        "replicas of one version disagree on counter semantics; \
                         refusing to combine them"
                    );
                    return None;
                }
                _ => semantics = Some(s),
            }
            total.errors += signals.errors;
            total.requests += signals.requests;
            histograms.merge(&hist);
        }
        semantics.map(|s| (total, s, histograms))
    }

    /// 看护范围内本部署的副本，返回 (名字, podIP)。还没有 IP 的副本
    /// （ContainerCreating）也列出来，它的 IP 为空串。
    async fn list_canary_pods(&self) -> SFResult<Vec<(String, String)>> {
        let out = self
            .run(
                &self.config.kubectl_bin.clone(),
                &[
                    "-n",
                    &self.config.namespace,
                    "get",
                    "pods",
                    "-l",
                    &format!("{}={}", cog_core::topology::LABEL_NAME, self.config.deployment),
                    "-o",
                    "jsonpath={range .items[*]}{.metadata.name}{\" \"}{.status.podIP}{\"\\n\"}{end}",
                ],
                None,
            )
            .await?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next()?;
                Some((name.to_string(), parts.next().unwrap_or("").to_string()))
            })
            .collect())
    }

    /// 看护范围内的副本，按「本次滚动之前就存在」分成旧组与新组（各返回 podIP）。
    ///
    /// 旧组跑上一版、新组跑候选，判据只在两组之间比才有意义。判据取"滚动前
    /// 已有的 Pod 名单"而不是镜像名或创建时间：浮动签重推时新旧镜像同名，
    /// 创建时间又要跟本进程记录的滚动起点对标，两者都不如名字集合直接。
    async fn canary_pod_groups(
        &self,
        pre_rollout: &HashSet<String>,
    ) -> SFResult<(Vec<String>, Vec<String>)> {
        let mut old = Vec::new();
        let mut new = Vec::new();
        for (name, ip) in self.list_canary_pods().await? {
            // 没有 IP 的副本抓不了，不进入任何一组：新副本还在拉镜像时
            // 新组为空，看护自然判"没有证据"。
            if ip.is_empty() {
                continue;
            }
            if pre_rollout.contains(&name) {
                old.push(ip);
            } else {
                new.push(ip);
            }
        }
        Ok((old, new))
    }

    /// 本次滚动开始前已在跑的 Pod 名单。拿不到时返回 `None`：宁可整轮跳过
    /// 指标闸门，也不能把新旧副本混作一组去比。
    async fn pre_rollout_pods(&self) -> Option<HashSet<String>> {
        let pods = self.list_canary_pods().await.ok()?;
        Some(pods.into_iter().map(|(name, _)| name).collect())
    }

    /// 金丝雀看护的阈值比对，一拍一次。
    ///
    /// `window` 是两侧同拍的参考点，`old`/`new` 是此刻的读数：两侧的速率与 p99
    /// 各自由**本侧的两个点**得出，不能拿一侧的参考点去减另一侧的计数——那是两个
    /// 进程各自的计数器，相减没有意义。
    ///
    /// 每拍把两条判据的结局写进 `coverage`：读数还是缺证据、缺在哪一侧、什么原因。
    /// 只判回归而不留这件事，会让「整轮没测到」在台账上长得和「测了没回归」一样。
    fn compare_metrics(
        &self,
        window: &CanaryWindow,
        old: &SideRead,
        new: &SideRead,
        coverage: &mut GateCoverage,
    ) -> SFResult<()> {
        // 分位数只在这段两点窗口内到达过请求时才存在。读不出来不是 0——用 0 当
        // 基线去比会把任何一次观测都判成回归，也会把「没测到」写成「延迟很好」。
        let baseline_p99 = p99_between(&window.old.hist, &old.hist);
        let candidate_p99 = p99_between(&window.new.hist, &new.hist);
        let outcome = latency_outcome(baseline_p99, candidate_p99);
        debug!("canary latency gate: {outcome}");
        coverage.record("latency", outcome);
        let latency_cause = latency_missing_cause(baseline_p99, candidate_p99);
        if latency_cause.is_some() {
            coverage.record_missing(
                "latency",
                latency_cause,
                latency_why(baseline_p99, candidate_p99),
            );
        }
        if let (LatencyRead::Measured(b), LatencyRead::Measured(c)) = (baseline_p99, candidate_p99)
        {
            if b > 0.0 && c > b * self.config.canary_p99_multiplier {
                return Err(SFError::Agent(format!(
                    "canary p99 regressed: {c:.0}ms > baseline {b:.0}ms x {}",
                    self.config.canary_p99_multiplier
                )));
            }
        }
        // 两侧语义不同时 `error_rate_gate` 自己报 `semantics-mismatch`：那两段历史
        // 各自连续但不可比，重取参考点治不了它，只有说出来。
        let read = error_rate_gate(window, old, new, self.config.canary_min_requests_for_rate);
        debug!(
            cluster = %self.cluster,
            "canary error-rate gate: {}", read.label()
        );
        coverage.record("error-rate", read.label());
        if let Some((cause, why)) = read.blind() {
            coverage.record_missing("error-rate", Some(cause), why);
        }
        if let RateRead::Measured {
            candidate,
            baseline,
        } = read
        {
            if candidate > baseline * self.config.canary_error_rate_multiplier && candidate > 0.01 {
                return Err(SFError::Agent(format!(
                    "canary error rate regressed: {candidate:.4} > baseline {baseline:.4} x {}",
                    self.config.canary_error_rate_multiplier
                )));
            }
        }
        Ok(())
    }

    async fn record(
        &self,
        candidate: &PromotionCandidate,
        status: PromotionStatus,
        outcome: &str,
    ) -> SFResult<String> {
        let now = chrono::Utc::now();
        let rec = PromotionRecord {
            id: uuid::Uuid::new_v4().to_string(),
            change_id: candidate.change_id.clone(),
            level: candidate.level.clone(),
            // 拉取端执行的是推送端已经分好的级，自己不做分级。
            gate_kind: None,
            decision_reason: format!("gitops pull ({})", self.cluster),
            cluster: self.cluster.clone(),
            status,
            outcome: outcome.to_string(),
            eval_summary: candidate.eval_summary.as_ref().map(|r| r.summary.clone()),
            created_at: now,
            updated_at: now,
        };
        let id = rec.id.clone();
        self.ledger.record(rec).await?;
        Ok(id)
    }
}

/// This loop's name in the liveness census.
pub const GITOPS_PULLER_LOOP: &str = "gitops_puller";

/// 拉取端后台循环入口（插件 spawn）。
pub async fn run_puller_loop(puller: Arc<GitOpsPuller>, shutdown: cog_core::ShutdownSignal) {
    // 本地路径仓库（如 Pod 内挂载的 /host-git，属主 root）会撞 git
    // dubious-ownership 检查。safe.directory 只有 global 配置被采信（-c
    // 与 GIT_CONFIG_* env 实测均无效，2026-08-06 主 Pod 内验证），启动时
    // 幂等写入；HOME 不可写时失败不致命（后续 poll 报错可见）。
    if !puller.config.repo_url.contains("://") && !puller.config.repo_url.contains('@') {
        let _ = tokio::process::Command::new("git")
            .args([
                "config",
                "--global",
                "--add",
                "safe.directory",
                &puller.config.repo_url,
            ])
            .output()
            .await;
    }
    let interval = Duration::from_secs(puller.config.poll_interval_secs);
    info!(
        repo = %puller.config.repo_url,
        branch = %puller.config.branch,
        cluster = %puller.cluster,
        interval_secs = interval.as_secs(),
        "GitOps puller loop started"
    );
    // The GitOps puller is what brings the cluster's desired state in. A puller
    // that died is already visible: the loop is on a supervised cadence, its
    // beat stops advancing, and background_loop_stalled says so. What was not
    // visible is a puller that is cycling and failing -- the beat is stamped at
    // the top of every cycle whether or not the poll returned, so liveness stays
    // green while the cluster takes in nothing. Each poll's outcome is published
    // inside `poll_once`, on both branches, so the two can be told apart.
    //
    // Awaited in place: the setup above is done once, and what a caller waits on
    // here is the loop itself.
    let _ = cog_core::loop_health::spawn(
        GITOPS_PULLER_LOOP,
        cog_core::loop_health::Cadence::Periodic(interval),
        shutdown.clone(),
        // Rebuilt per attempt, so everything the body consumes is cloned here.
        move |beat| {
            let puller = Arc::clone(&puller);
            let shutdown = shutdown.clone();
            async move {
                let mut ticker = tokio::time::interval(interval);
                loop {
                    // Stamped on every cycle, pulled or not: a poll that found no new rev is
                    // the ordinary state, and it must not read as a puller that stopped.
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = shutdown.wait() => break,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {
                            // The outcome reading is published inside `poll_once`,
                            // so every attempt leaves a row whether or not it returns.
                            if let Err(e) = puller.poll_once().await {
                                warn!(error = %e, "GitOps puller poll failed");
                            }
                        }
                    }
                }
            }
        },
    )
    .await;
}

/// 把配置里的指标地址套到某个副本上：只换 host，scheme/端口/路径照旧。
///
/// 配置里那个 `localhost` 的含义是「每个 Pod 自己的那个端点」，而不是「拉取
/// 进程所在 Pod 的端点」。看护要读的是被观测的副本，所以把 host 换成它的
/// Pod IP。地址形态解析不出来时返回 `None`：宁可这一轮不抓，也不要拿一个
/// 猜出来的地址去下结论。
fn metrics_url_for_pod(base: &str, ip: &str) -> Option<String> {
    let (scheme, rest) = base.split_once("://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    // 端口跟着配置走；裸 host 或端口非数字时按没有端口处理。
    let port = match authority.rsplit_once(':') {
        Some((_, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            format!(":{p}")
        }
        _ => String::new(),
    };
    // IPv6 字面量要带方括号，否则拼出的 authority 无法解析。
    let host = if ip.contains(':') {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    Some(format!("{scheme}://{host}{port}{path}"))
}

/// 一次抓取到的原始计数。错误率与 p99 都不在这里算：怎么算取决于正文声明的
/// 计数器语义与两次抓取的对比，那只有拿到第二个观测点方才知道。
#[derive(Debug, Clone, Copy, PartialEq)]
struct CanarySignals {
    errors: f64,
    requests: f64,
}

/// 一次抓取到的延迟直方图累积桶，按序列（标签集去掉 `le`）分组。
///
/// 桶是累积量，单点只说明「进程启动以来」；要给出一段窗口内的分位数，必须留
/// 两个点做差。所以抓取的产物里要带上这一份原始桶，而不只是一个算好的数。
#[derive(Debug, Clone, Default, PartialEq)]
struct HistogramSnapshot {
    /// 标签集（去掉 `le`）→ 每个上界及其累积计数，按上界升序。
    series: std::collections::BTreeMap<String, Vec<(f64, u64)>>,
}

/// 正文声明的计数器取值含义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CounterSemantics {
    /// `_total` 是自进程启动以来的累积量：两次抓取相减就是这中间发生的事，
    /// 速率只能由增量得出。
    Cumulative,
    /// `_total` 是一段滑动窗口内样本的求和：它会随样本老化而下降，两点相减
    /// 只是窗口边界的抖动，唯一可用的速率是「值本身相除」。
    Windowed,
}

impl CounterSemantics {
    /// Named for readings that have to say which two semantics disagreed.
    fn label(&self) -> &'static str {
        match self {
            Self::Cumulative => "cumulative",
            Self::Windowed => "windowed",
        }
    }
}

/// Why one tick produced no rate on one side.
///
/// The two are different facts with different owners: too few requests is the
/// deployment's traffic, while a cumulative counter that went backwards
/// contradicts what the body declares about itself — nothing about the declared
/// semantics allows it, so the delta is not a count and no reading can be
/// formed from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateMiss {
    /// Fewer than `min_requests` new requests in the window: a rate over too
    /// small a denominator says more about the denominator than about the
    /// version.
    NoTraffic,
    /// The cumulative counter decreased between the two reads.
    CounterWentBackwards,
}

impl RateMiss {
    fn why(&self) -> &'static str {
        match self {
            Self::NoTraffic => "too few new requests in the window",
            Self::CounterWentBackwards => {
                "the cumulative counter decreased between two reads, which its \
                 declared semantics do not allow"
            }
        }
    }
}

/// 一侧（旧版本或候选）在一次抓取里的观测。
///
/// 带上「刮的是哪一组副本」与「正文声明什么语义」：这两样一变，这一读与之前那读
/// 就不再是同一段连续历史，参考点必须重取。
#[derive(Debug, Clone)]
struct SideRead {
    /// 被观测的副本 IP 集合，拼成一个串。
    pods: String,
    semantics: CounterSemantics,
    signals: CanarySignals,
    hist: HistogramSnapshot,
}

/// 一段判据窗：旧版本与候选各自在这一拍上的参考读数。
///
/// 两侧必须**同拍**取参考点。一边从进程启动起算、另一边从被观测起算，两个分位数
/// 描述的时间长度就差着一个数量级——旧副本已经跑了一整天、候选才几分钟——比它们
/// 等于拿两个时间尺度在比，而这个差会静默地把闸门推宽或推窄。把两侧参考点放进
/// 同一个值里，就没法只重取其中一侧。
#[derive(Debug, Clone)]
struct CanaryWindow {
    old: SideRead,
    new: SideRead,
}

impl CanaryWindow {
    /// 两侧都还在观测同一组副本、同一套语义，这个窗才接着用。任一侧变了就整窗
    /// 重取——只重取一侧会让两侧的起算点分开，那正是这个值要杜绝的事。
    fn holds(&self, old: &SideRead, new: &SideRead) -> bool {
        self.old.same_observation(old) && self.new.same_observation(new)
    }
}

impl SideRead {
    /// 两次抓取观测的是同一组副本、同一套计数器语义。
    fn same_observation(&self, other: &SideRead) -> bool {
        self.pods == other.pods && self.semantics == other.semantics
    }
}

/// 一段观测窗里读延迟分位数的结果。
///
/// 四种「读不到」是四个不同的事实：正文里根本没有这条序列（这一版一生没服务过
/// 计时请求），序列在但窗口内没有新观测（没有流量到达被观测的副本），序列在两个
/// 观测点之间重启过（两个计数不是一段连续历史），序列读不出分位数（正文不是一份
/// 能读的直方图）。合成一句话会让它们互相冒充，而「候选根本不接流量」正是最该被
/// 看见的那一种。
#[derive(Debug, Clone, Copy, PartialEq)]
enum LatencyRead {
    /// 窗口内的 p99（毫秒）。
    Measured(f64),
    NoSeries,
    NoObservations,
    Restarted,
    Malformed,
}

impl LatencyRead {
    fn label(&self) -> &'static str {
        match self {
            Self::Measured(_) => "measured",
            Self::NoSeries => "no-series",
            Self::NoObservations => "no-observations",
            Self::Restarted => "restarted",
            Self::Malformed => "malformed",
        }
    }

    /// What kind of missing reading this is, or `None` when it read.
    fn missing_cause(&self) -> Option<MissingCause> {
        match self {
            Self::Measured(_) => None,
            // Nothing served, or nothing served *here*: the same gate reads
            // fine once traffic arrives, so the surface is not the problem.
            Self::NoSeries | Self::NoObservations => Some(MissingCause::NoTraffic),
            // The body is not a histogram that can be read at all. No amount of
            // traffic fixes that.
            Self::Malformed => Some(MissingCause::Unusable),
            // The counters were reset between the two reads, so they are not one
            // continuous history. Not a blind gate: a restart during the watch
            // already fails the canary through the pod signal, so this reading
            // cannot be the only thing that noticed.
            Self::Restarted => Some(MissingCause::NoTraffic),
        }
    }
}

/// Why a gate could not read, split by who can change it.
///
/// "No reading" is not one condition. A gate that is quiet because nothing was
/// served is idle, and it reads fine under traffic; raising that as a fault
/// leaves a permanent alert on a healthy deployment, and an alert that is
/// always firing is read as no alert at all. A gate that cannot read because
/// the two sides are not comparable, or because the body is not a readable
/// histogram, is a judgement surface that does not work — and a roll that
/// changed the counter semantics is what created it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MissingCause {
    NoTraffic,
    Unusable,
}

impl MissingCause {
    fn label(&self) -> &'static str {
        match self {
            Self::NoTraffic => "no-traffic",
            Self::Unusable => "unusable",
        }
    }

    /// The worse of two causes: an unusable side is what names the blindness,
    /// whichever side the idle one was on.
    fn worst(self, other: Option<Self>) -> Self {
        match other {
            Some(MissingCause::Unusable) => MissingCause::Unusable,
            _ => self,
        }
    }
}

/// 一拍错误率判据的读数。三种「读不到」是三个不同的事实，都不是「通过」。
///
/// 两侧语义不同是「两段各自连续的历史不可比」，不是「某一读与之前那读不连续」：
/// 旧组两点都出自旧二进制、候选两点都出自新二进制，各自的历史都是连续的，缺的是
/// 一条能同时解释两侧的读法。所以它属于这条判据，不属于 `CanaryWindow::holds`——
/// 落进整窗重取只会让它每拍重取一次、永远比不了，而台账上只剩一个越滚越大的
/// `window_resets` 计数，读的人分不出病因。
#[derive(Debug, Clone, Copy, PartialEq)]
enum RateRead {
    Measured {
        candidate: f64,
        baseline: f64,
    },
    /// 候选侧窗口内新增请求不到下限：一条 5xx 就能把小增量抬到任意高。
    NoDelta(RateMiss),
    /// 基线一侧没有读数：没有基线的相对量就没有相对判据。
    NoBaseline(RateMiss),
    /// 两侧正文声明的计数器语义不同，没有任何单一读法能同时解释两侧。
    /// Both semantics are carried along: this almost always means a roll changed
    /// the semantics the exporter declares, and a reader needs to know which
    /// side went from what to what, not merely that they differ.
    SemanticsMismatch {
        old: CounterSemantics,
        new: CounterSemantics,
    },
}

impl RateRead {
    fn label(&self) -> &'static str {
        match self {
            Self::Measured { .. } => "measured",
            Self::NoDelta(_) => "no-delta",
            Self::NoBaseline(_) => "no-baseline",
            Self::SemanticsMismatch { .. } => "semantics-mismatch",
        }
    }

    /// The cause of the missing reading plus a sentence a reader can act on, or
    /// `None` when this tick read.
    ///
    /// They come back together on purpose: the cause decides whether this is
    /// worth an alert, the sentence decides whether whoever reads that alert
    /// knows where to look. Two methods would leave a caller free to take one
    /// and drop the other.
    fn blind(&self) -> Option<(MissingCause, String)> {
        match self {
            Self::Measured { .. } => None,
            Self::SemanticsMismatch { old, new } => Some((
                MissingCause::Unusable,
                format!(
                    "the two sides declare different counter semantics \
                     (old={} new={}), so no single reading explains both",
                    old.label(),
                    new.label()
                ),
            )),
            Self::NoDelta(miss) | Self::NoBaseline(miss) => Some((
                match miss {
                    RateMiss::NoTraffic => MissingCause::NoTraffic,
                    RateMiss::CounterWentBackwards => MissingCause::Unusable,
                },
                format!(
                    "{} on the {} side",
                    miss.why(),
                    if matches!(self, Self::NoDelta(_)) {
                        "candidate"
                    } else {
                        "baseline"
                    }
                ),
            )),
        }
    }
}

/// 一轮看护里每条判据实际拿到了什么。
///
/// 取不到数不是「通过」。整轮滚动的结论若不带这件事，读读数的人会把一次什么都没
/// 测到的放行读成「延迟与错误率都验过了」——而在这个部署上，那正是常态。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct GateCoverage {
    /// 整轮没做指标比对的确定性原因。没配 metrics 地址、或滚动前拿不到副本名单，
    /// 两者都不是缺陷，但也不能长得像「比过了没回归」。
    metrics_off: Option<&'static str>,
    /// 配了地址、名单也拿到了，却整轮没起算过参考点：候选或旧组始终抓不到。
    no_window: bool,
    /// 参考点被整窗重取的次数：副本名单换过、或正文声明的语义变过。
    window_resets: u32,
    /// 每一拍都跑了的 Pod 健康检查次数（跑过即通过，否则看护已中止）。
    pod_checks: u32,
    /// (判据, 结局) → 拍数。结局名带得出病因而非只说「跳过了」。
    outcomes: std::collections::BTreeMap<(String, String), u32>,
    /// (gate, cause) → why that tick produced no reading. Separate from
    /// `outcomes`: that table is the ledger (how many ticks per gate per
    /// outcome), this one carries the attribution — under one `no-delta` label,
    /// an idle window and a counter running backwards are handled differently.
    missing: std::collections::BTreeMap<(String, MissingCause), BlindTicks>,
}

/// Ticks one gate accumulated on one cause, and how the first of them read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlindTicks {
    ticks: u32,
    /// What the first such tick said. Later ticks with the same cause say the
    /// same thing, so one is enough — and it keeps a sentence that grows with
    /// the streak out of the alert.
    why: String,
}

/// A gate that produced no reading in a whole watch, for a cause other than an
/// idle deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlindGate {
    gate: &'static str,
    cause: MissingCause,
    ticks: u32,
    why: String,
}

impl BlindGate {
    /// A sentence fit for the alert surface: which gate, how many ticks, why,
    /// and what that cost the promotion. The "let through" half is not optional:
    /// the subject of this alert is not that something could not be read, it is
    /// that a roll was promoted while this gate was not there to judge it.
    fn message(&self, ticks_in_watch: u32) -> String {
        if self.gate == WHOLE_WATCH_GATE {
            return format!(
                "canary gates: no gate ran in any of the {ticks_in_watch} ticks of the watch \
                 — {}; the roll was allowed through with no metric judgement",
                self.why
            );
        }
        format!(
            "canary {} gate: no reading in any of the {ticks_in_watch} ticks of the watch \
             ({} could not be read) — {}; the roll was allowed through without this gate",
            self.gate, self.ticks, self.why
        )
    }
}

impl GateCoverage {
    fn record(&mut self, gate: &str, outcome: impl Into<String>) {
        *self
            .outcomes
            .entry((gate.to_string(), outcome.into()))
            .or_default() += 1;
    }

    /// Record why this tick had no reading (pass `None` when it read one).
    fn record_missing(&mut self, gate: &str, cause: Option<MissingCause>, why: String) {
        let Some(cause) = cause else {
            return;
        };
        let entry = self
            .missing
            .entry((gate.to_string(), cause))
            .or_insert(BlindTicks { ticks: 0, why });
        entry.ticks += 1;
    }

    /// The gates that produced no reading all watch for a cause other than
    /// "there was no traffic".
    ///
    /// This is the only tier worth an alert. The idle tier means no more than
    /// "this gate did not take part this time": the same gate reads fine under
    /// traffic, so raising it as a fault leaves a permanent alert on a healthy
    /// but idle deployment — and an alert that is always firing is read as no
    /// alert at all.
    ///
    /// One reading anywhere in the watch is enough to disqualify a gate: that
    /// tick produced a verdict, and the blind ticks after it changed nothing
    /// about what the promotion rested on.
    fn blind_gates(&self) -> Vec<BlindGate> {
        let mut out: Vec<BlindGate> = CANARY_GATES
            .iter()
            .filter(|gate| !self.measured(gate))
            .filter_map(|gate| {
                // One gate can carry several causes (semantics first, an
                // unreadable body later). Report the heaviest: a reader wants to
                // know why the gate cannot stand, not a tally.
                self.missing
                    .iter()
                    .filter(|((g, cause), _)| g == gate && *cause == MissingCause::Unusable)
                    .max_by_key(|((_, cause), t)| (*cause, t.ticks))
                    // The cause comes from the entry that matched rather than
                    // being written in: hard-coding it means the day this filter
                    // widens the alert names the wrong cause, and a wrong cause
                    // is harder to chase than a missing one.
                    .map(|((_, cause), t)| BlindGate {
                        gate,
                        cause: *cause,
                        ticks: t.ticks,
                        why: t.why.clone(),
                    })
            })
            .collect();
        // A whole watch without ever forming a reference point: neither gate
        // ran even once. Per gate that reads as "nothing recorded", so only a
        // verdict of its own says the observation surface was never up (an
        // unreachable endpoint, a network policy refusing the scrape).
        if self.no_window {
            out.push(BlindGate {
                gate: WHOLE_WATCH_GATE,
                cause: MissingCause::Unusable,
                ticks: self.pod_checks,
                why: "the candidate and the old group were never both scrapeable, so no \
                       gate ever ran"
                    .to_string(),
            });
        }
        out
    }

    fn outcomes_of(&self, gate: &str) -> Vec<String> {
        let mut counts: Vec<String> = self
            .outcomes
            .iter()
            .filter(|((g, _), _)| g == gate)
            .map(|((_, label), n)| format!("{label} x{n}"))
            .collect();
        counts.sort();
        counts
    }

    /// 这条判据整轮有没有拿到过可比读数。
    fn measured(&self, gate: &str) -> bool {
        self.outcomes
            .get(&(gate.to_string(), "measured".to_string()))
            .copied()
            .unwrap_or(0)
            > 0
    }

    fn one_gate(&self, gate: &str) -> String {
        let counts = self.outcomes_of(gate);
        // 一次都没跑也是一条事实，显式写出来：漏掉它，读者分不清「这条判据整轮
        // 没执行」和「执行了且在结论里没被提到」。
        let counts = if counts.is_empty() {
            "not-run".to_string()
        } else {
            counts.join(" ")
        };
        let tag = if self.measured(gate) {
            "measured".to_string()
        } else if self
            .missing
            .contains_key(&(gate.to_string(), MissingCause::Unusable))
        {
            // Two ways to have no reading, and the ledger has to tell them
            // apart at a glance: `unusable` is a gate that does not stand (which
            // someone has to act on), a bare NO-EVIDENCE is an idle window.
            format!("NO-EVIDENCE/{}", MissingCause::Unusable.label())
        } else {
            "NO-EVIDENCE".to_string()
        };
        format!("{gate}={tag}[{counts}]")
    }

    /// 一条能进台账的话：哪几条判据真的给了读数、哪几条整轮没有证据、各是什么原因。
    fn summary(&self) -> String {
        if let Some(reason) = self.metrics_off {
            return format!(
                "gates: metrics off ({reason}); pods=ok x{}",
                self.pod_checks
            );
        }
        if self.no_window {
            return format!(
                "gates: NO-EVIDENCE (the candidate and the old group were never both \
                 scrapeable); pods=ok x{}",
                self.pod_checks
            );
        }
        let resets = if self.window_resets > 0 {
            format!(" window-resets={}", self.window_resets)
        } else {
            String::new()
        };
        let gates: Vec<String> = CANARY_GATES.iter().map(|g| self.one_gate(g)).collect();
        format!(
            "gates: pods=ok x{}{resets} {}",
            self.pod_checks,
            gates.join(" "),
        )
    }
}

/// 两次抓取之间的错误率，按正文声明的计数器语义解释。
///
/// 累积语义下用「生命周期总量」相除，得到的是整段进程历史的平均错误率——
/// 金丝雀自己回归时它几乎不动，闸门形同虚设。两次抓取之间新增样本不足
/// `min_requests` 时返回 `None`：一条 5xx 就能把很小的增量抬到任意高的比值，
/// 据此下结论会把好版本判成回归。没有证据就是没有证据，返回 `None` 而不是 0。
fn error_rate(
    baseline: CanarySignals,
    current: CanarySignals,
    semantics: CounterSemantics,
    min_requests: f64,
) -> Result<f64, RateMiss> {
    match semantics {
        CounterSemantics::Windowed => {
            if current.requests > 0.0 {
                Ok(current.errors / current.requests)
            } else {
                Err(RateMiss::NoTraffic)
            }
        }
        CounterSemantics::Cumulative => {
            let requests = current.requests - baseline.requests;
            let errors = current.errors - baseline.errors;
            // A cumulative counter only rises. Either one falling means the
            // values contradict the semantics the body declares (or a restart
            // zeroed them), so the delta is not a count of anything. The two
            // causes are reported apart: this one is a broken value surface,
            // whereas too small a delta is merely an idle window — and they are
            // handled very differently.
            if errors < 0.0 || requests < 0.0 {
                return Err(RateMiss::CounterWentBackwards);
            }
            if requests < min_requests {
                return Err(RateMiss::NoTraffic);
            }
            Ok(errors / requests)
        }
    }
}

/// 延迟直方图的桶序列名。网关把请求延迟以毫秒记在 `http_request_duration_ms`
/// 下，正文里从不存在以秒记的同名序列。
const LATENCY_BUCKET_SERIES: &str = "http_request_duration_ms_bucket{";

/// 从 Prometheus 文本面读出原始计数、声明的计数器语义，以及延迟直方图的累积桶。
/// 纯函数：输入是抓取到的正文，输出只由正文决定，便于对着真实输出形态做断言。
fn parse_prometheus_signals(body: &str) -> (CanarySignals, CounterSemantics, HistogramSnapshot) {
    let mut error_total = 0.0f64;
    let mut request_total = 0.0f64;
    let mut semantics = CounterSemantics::Windowed;
    let mut histograms = HistogramSnapshot::default();
    for line in body.lines() {
        // 探针与抓取器的序列不进判据：它们不可能失败，留在分母里会让一个只影响
        // 业务端点的回归读不出来。过滤必须落在读侧——抓到的正文可能来自还在跑
        // 旧版本的副本，也可能带着生产者停下之前写下的累计量。
        if cog_core::series_endpoint(line).is_some_and(cog_core::is_infra_endpoint) {
            continue;
        }
        if let Some(rest) = line.strip_prefix(COUNTER_SEMANTICS_MARKER) {
            semantics = match rest.trim() {
                COUNTER_SEMANTICS_CUMULATIVE => CounterSemantics::Cumulative,
                _ => CounterSemantics::Windowed,
            };
        } else if line.starts_with("http_requests_total") {
            // 5xx 也是请求。把它排除在分母外会把错误率系统性放大，
            // 于是好版本被少报的成功数判成坏版本。
            let value = parse_series_value(line);
            request_total += value;
            if line.contains("status=\"5") {
                error_total += value;
            }
        } else if line.starts_with(LATENCY_BUCKET_SERIES) {
            histograms.push(line);
        }
    }
    (
        CanarySignals {
            errors: error_total,
            requests: request_total,
        },
        semantics,
        histograms,
    )
}

impl HistogramSnapshot {
    /// 记下一条 `_bucket` 行，按它所属序列的标签集分组。
    fn push(&mut self, line: &str) {
        let (Some(open), Some(close)) = (line.find('{'), line.rfind('}')) else {
            return;
        };
        let labels = &line[open + 1..close];
        let Some((bound, count)) = label_value(labels, "le")
            .and_then(parse_bound)
            .zip(Some(parse_series_value(line)))
        else {
            return;
        };
        let count = if count < 0.0 { 0 } else { count as u64 };
        let series = self.series.entry(without_le_label(labels)).or_default();
        // 正文不一定按上界升序；分位数依赖顺序，读取时先排好。
        series.push((bound, count));
        series.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// 并入同一版本另一个副本的桶。同一版本的副本是同一个进程模型，桶界相同，
    /// 逐序列逐上界相加即得这一版的整体画像；合成只发生在同版本副本之间，
    /// 新旧版本合成正是判据要分开比的东西。
    fn merge(&mut self, other: &HistogramSnapshot) {
        for (key, buckets) in &other.series {
            let series = self.series.entry(key.clone()).or_default();
            for (bound, count) in buckets {
                match series.iter_mut().find(|(b, _)| b == bound) {
                    Some(entry) => entry.1 += count,
                    None => series.push((*bound, *count)),
                }
            }
            series.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        }
    }
}

/// 一次抓取里某个标签值。只在标签边界上匹配，避免 `slot="1"` 被当成 `le`。
fn label_value<'a>(labels: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let mut search = 0usize;
    while let Some(found) = labels[search..].find(&needle) {
        let start = search + found;
        let value_start = start + needle.len();
        let value_end = value_start + labels[value_start..].find('"')?;
        if start == 0 || labels.as_bytes()[start - 1] == b',' {
            return Some(&labels[value_start..value_end]);
        }
        search = value_end + 1;
    }
    None
}

/// 标签集去掉 `le`：`le` 是被读的那一维，不属于标识一条序列的东西。
fn without_le_label(labels: &str) -> String {
    let Some(start) = labels.find("le=\"") else {
        return labels.to_string();
    };
    let Some(offset) = labels[start + 4..].find('"') else {
        return labels.to_string();
    };
    let end = start + 4 + offset + 1;
    let mut out = labels[..start].trim_end_matches(',').to_string();
    let tail = labels[end..].trim_start_matches(',');
    if !tail.is_empty() {
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(tail);
    }
    out
}

/// 桶上界。Prometheus 把无穷桶写成 `+Inf`，`f64` 认的是 `inf`，两者要搭上。
fn parse_bound(raw: &str) -> Option<f64> {
    match raw {
        "+Inf" | "Inf" | "inf" | "+inf" => Some(f64::INFINITY),
        other => other.parse().ok(),
    }
}

fn parse_series_value(line: &str) -> f64 {
    line.split_whitespace()
        .last()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// 一拍延迟闸门的结局。这条判据只有在两侧都有正读数时才给出结论。
///
/// 两侧各是一段连续历史里的两个计数点，任何一侧读不出数，这一拍就没有相对判据。
/// 两类病因都写进这一条标签里：候选那一侧读不出，恰恰是「候选根本没接流量」最该
/// 被看见的形态，不能被旧组的原因盖掉。
fn latency_outcome(baseline: LatencyRead, candidate: LatencyRead) -> String {
    match (baseline, candidate) {
        // 基线读作 0 时比值判据不存在：任何一次观测都大于 0，比下去等于把好版本
        // 判成回归。这与「基线读不出数」是同一类缺口，落同一个名字。
        (LatencyRead::Measured(b), LatencyRead::Measured(_)) if b <= 0.0 => {
            "no-baseline:non-positive".to_string()
        }
        (LatencyRead::Measured(_), LatencyRead::Measured(_)) => "measured".to_string(),
        (LatencyRead::Measured(_), c) => format!("no-candidate:{}", c.label()),
        (b, LatencyRead::Measured(_)) => format!("no-baseline:{}", b.label()),
        (b, c) => format!("no-baseline:{} no-candidate:{}", b.label(), c.label()),
    }
}

/// Which cause a latency tick could not read for, or `None` when it read.
///
/// The same facts the outcome label spells out (which side, reading what — both
/// sides' causes belong in that label); this answers who can change it. The
/// worse of the two sides wins: which side is idle does not change the verdict,
/// which side cannot be read decides whether this tick judged anything.
fn latency_missing_cause(baseline: LatencyRead, candidate: LatencyRead) -> Option<MissingCause> {
    match (baseline, candidate) {
        // Both sides read, and the baseline is positive: this tick judged.
        (LatencyRead::Measured(b), LatencyRead::Measured(_)) if b > 0.0 => None,
        // A zero baseline means no timed request reached the baseline in this
        // window — idle traffic, like a baseline that cannot be read at all, and
        // not a broken surface. It is the `no-baseline:non-positive` case.
        (LatencyRead::Measured(_), LatencyRead::Measured(_)) => Some(MissingCause::NoTraffic),
        (b, c) => match (b.missing_cause(), c.missing_cause()) {
            (None, None) => None,
            (None, Some(cause)) | (Some(cause), None) => Some(cause),
            // Both sides unreadable: the worse one wins, since which side is
            // idle does not change the verdict.
            (Some(b), Some(c)) => Some(c.worst(Some(b))),
        },
    }
}

/// A sentence naming which side of the latency gate could not be read, and as
/// what. Only called for ticks that had no reading.
fn latency_why(baseline: LatencyRead, candidate: LatencyRead) -> String {
    match (baseline, candidate) {
        (LatencyRead::Measured(b), LatencyRead::Measured(_)) if b > 0.0 => "measured".to_string(),
        (LatencyRead::Measured(b), _) if b <= 0.0 => {
            "the baseline side read a zero p99: no timed request reached it in this \
             window"
                .to_string()
        }
        (LatencyRead::Measured(_), c) => format!("the candidate side reads {}", c.label()),
        (b, LatencyRead::Measured(_)) => format!("the baseline side reads {}", b.label()),
        (b, c) => format!(
            "the baseline side reads {} and the candidate side reads {}",
            b.label(),
            c.label()
        ),
    }
}

/// 一拍错误率闸门的读数：两侧各按本侧的两点算出速率，再相除比。
///
/// 读不出候选侧的速率，与读不出基线侧的速率，是两个不同的缺口；两者都返回
/// 「没有证据」而不是 0——拿 0 当基线等于「任何超过 1% 的错误率都判回归」，
/// 会无差别回滚好版本。
fn error_rate_gate(
    window: &CanaryWindow,
    old: &SideRead,
    new: &SideRead,
    min_requests: f64,
) -> RateRead {
    // 两侧语义不同的那一拍在这里就出结论，不往下算：下面两个 `error_rate` 共用
    // 同一个 semantics，而语义不同的两侧没有一个共用读法——挑一侧的语义去解释
    // 另一侧，得到的是一条看着像读数、实则是错的基线速率。
    if old.semantics != new.semantics {
        return RateRead::SemanticsMismatch {
            old: old.semantics,
            new: new.semantics,
        };
    }
    let semantics = new.semantics;
    let candidate = error_rate(window.new.signals, new.signals, semantics, min_requests);
    let baseline = error_rate(window.old.signals, old.signals, semantics, min_requests);
    match (candidate, baseline) {
        (Ok(candidate), Ok(baseline)) => RateRead::Measured {
            candidate,
            baseline,
        },
        (Err(miss), _) => RateRead::NoDelta(miss),
        (Ok(_), Err(miss)) => RateRead::NoBaseline(miss),
    }
}

/// 两次抓取之间到达的观测的 99 分位，取最差的一条序列。
///
/// 累积桶描述的是进程一生，而金丝雀两侧的「一生」长短差得很远：旧副本从上一次
/// 滚动起就一直活着，候选才起来几分钟。直接比两者的累积量，等于拿旧组一整周的
/// 长尾去比候选的几分钟，偏向「别动」。两点做差才能让两侧落在同一个窗口里。
///
/// 取最差的那条序列：闸门要盯的是最先越界的那一条，「最后一行赢」会让结论随
/// 正文行序变化。
fn p99_between(earlier: &HistogramSnapshot, later: &HistogramSnapshot) -> LatencyRead {
    // 正文里一条延迟序列都没有：这一版一生没服务过被计时的请求。
    if later.series.is_empty() {
        return LatencyRead::NoSeries;
    }
    let mut worst: Option<f64> = None;
    let mut restarted = false;
    let mut malformed = false;
    for (key, buckets) in &later.series {
        let delta = match earlier.series.get(key) {
            Some(previous) => match delta_buckets(previous, buckets) {
                Some(delta) => delta,
                // 序列在两点之间重启过，差值不是一个计数，这条不提供证据。
                None => {
                    restarted = true;
                    continue;
                }
            },
            // 这段窗口之前没有观测点，整份累积量都落在窗口内。
            None => buckets.clone(),
        };
        // 桶差里一个观测都没有：这条序列在窗口内是安静的。这与「读不出分位数」
        // 是两件事，先分开——分位数函数对二者都返回 `None`。
        if delta.last().map(|(_, count)| *count).unwrap_or(0) == 0 {
            continue;
        }
        match quantile_from_buckets(&delta, 0.99) {
            Some(q) => worst = Some(worst.map_or(q, |w: f64| w.max(q))),
            None => malformed = true,
        }
    }
    match worst {
        Some(q) => LatencyRead::Measured(q),
        // 一个数都没读出来时先报更具体的病因：正文本身读不出分位数，比「这段
        // 时间没观测」更能说明问题。
        None if malformed => LatencyRead::Malformed,
        None if restarted => LatencyRead::Restarted,
        None => LatencyRead::NoObservations,
    }
}

/// 同一条序列两个累积读数之间的增量。
///
/// 计数下降只可能是进程被换掉、序列从头开始，这时的差值不是观测数；返回 `None`
/// 让调用方跳过这条，而不是把负增量夹成 0 —— 夹零会破坏桶的单调性，分位数插值
/// 依赖的正是它。
fn delta_buckets(earlier: &[(f64, u64)], later: &[(f64, u64)]) -> Option<Vec<(f64, u64)>> {
    let mut out = Vec::with_capacity(later.len());
    for (bound, count) in later {
        let previous = earlier
            .iter()
            .find(|(b, _)| b == bound)
            .map(|(_, c)| *c)
            .unwrap_or(0);
        if *count < previous {
            return None;
        }
        out.push((*bound, count - previous));
    }
    Some(out)
}

/// 一条序列累积桶上的分位数，与 Prometheus 的 `histogram_quantile` 同法插值。
///
/// 与仪表盘用同一个算法，是为了让人在面板上看到的数与闸门据以判定的数是同一个
/// ——两个答案对同一个问题，迟早会有一个是错的。
fn quantile_from_buckets(buckets: &[(f64, u64)], q: f64) -> Option<f64> {
    let (top_bound, total) = *buckets.last()?;
    // 没有 `+Inf` 桶就不是一组能读的直方图；没有观测就没有可排的名次。
    if !top_bound.is_infinite() || total == 0 {
        return None;
    }
    let rank = q * total as f64;

    let mut lower_bound = 0.0f64;
    let mut lower_count = 0u64;
    for (bound, count) in buckets {
        if (*count as f64) >= rank {
            if !bound.is_finite() {
                // 名次落在 `+Inf` 桶里，只能说答案不低于最后一个有限上界。
                return Some(lower_bound);
            }
            let in_bucket = count - lower_count;
            if in_bucket == 0 {
                return Some(*bound);
            }
            let fraction = (rank - lower_count as f64) / in_bucket as f64;
            return Some(lower_bound + (*bound - lower_bound) * fraction);
        }
        lower_bound = *bound;
        lower_count = *count;
    }
    None
}

/// The JSON document inside the config ConfigMap blob.
///
/// Anything unreadable yields `Null`, which compares as a change against every
/// section of a readable document: the failure direction is a rollout that was
/// not needed, never a section that silently stays inert.
fn config_document(manifest: &str) -> serde_json::Value {
    serde_yaml::from_str::<serde_yaml::Value>(manifest)
        .ok()
        .and_then(|blob| {
            blob.get("data")
                .and_then(|data| data.get(cog_core::config_sections::CONFIG_DOCUMENT_KEY))
                .and_then(|text| text.as_str())
                .map(str::to_string)
        })
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(serde_json::Value::Null)
}

/// Names of the workloads whose pod template reads the config ConfigMap.
///
/// Read from the manifest rather than listed in code, so a workload that starts
/// mounting the config is rolled without anyone remembering to add it here. Any
/// workload kind with a pod template counts; what makes a workload a consumer is
/// the read, not its kind.
///
/// 读的形态走 [`crate::mainline_deployer::CONFIG_CONSUMPTION_PATHS`]——与部署器从集群读消费者的那一
/// 面**共用同一份清单**。只认卷里的 `configMap` 会让一个经 `envFrom` 读这份文档的
/// 工作负载在这一面不存在：部署端会滚它、交付端不会，两份答案各自都说得通。
fn mounters_of_config(manifest: &str) -> SFResult<Vec<(&'static str, String)>> {
    use serde::Deserialize;

    let mut out = Vec::new();
    for doc in serde_yaml::Deserializer::from_str(manifest) {
        // A document that cannot be read ends this call rather than being
        // skipped. `serde_yaml` hands back the same errored document without
        // advancing the parser, so "skip it and read the next one" is a loop
        // that never returns -- a core burnt with no syscall and no log, which
        // looks exactly like a slow manifest. Stopping the whole roll is the
        // loud half of the choice: a list that came back short would leave the
        // workloads it missed on the previous configuration with nothing said.
        let yaml = serde_yaml::Value::deserialize(doc)
            .map_err(|e| SFError::Config(format!("manifest is not readable as YAML: {e}")))?;
        // Read the fields through the JSON view: the two value types address a
        // nested field differently, and one of them has to be picked so the
        // lookups read the same here as everywhere else in this file.
        let value = serde_json::to_value(yaml)
            .map_err(|e| SFError::Config(format!("manifest document is not JSON: {e}")))?;
        let Some(kind) = value
            .get("kind")
            .and_then(|k| k.as_str())
            .and_then(crate::workload_kind)
        else {
            continue;
        };
        // The reading is the one the manifest face can take: a kind whose pods
        // live per run has nothing to restart.
        if !kind.long_lived_pods {
            continue;
        }
        let Some(spec) = value.pointer(&format!("/{}", kind.pod_template.replace('.', "/"))) else {
            continue;
        };
        let mounts = crate::mainline_deployer::CONFIG_CONSUMPTION_PATHS
            .iter()
            .any(|path| {
                crate::mainline_deployer::config_path_values(spec, path)
                    .iter()
                    .any(|name| name == cog_core::config_sections::CONFIG_CONFIGMAP)
            });
        if !mounts {
            continue;
        }
        if let Some(name) = value.pointer("/metadata/name").and_then(|n| n.as_str()) {
            // The resource word travels with the name: the caller patches what
            // the manifest says this object is, not what the last manifest it
            // rolled happened to be.
            out.push((kind.resource, name.to_string()));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rs_doc(specs: &[(&str, &str, &str)]) -> String {
        let items: Vec<serde_json::Value> = specs
            .iter()
            .map(|(owner, name, image)| {
                serde_json::json!({
                    "metadata": {
                        "name": format!("{owner}-{name}"),
                        "ownerReferences": [{"kind": "Deployment", "name": owner}],
                    },
                    "spec": {"template": {"spec": {"containers": [
                        {"name": "app", "image": image}
                    ]}}},
                })
            })
            .collect();
        serde_json::json!({"items": items}).to_string()
    }

    /// 候选镜像还留在本部署的 ReplicaSet 历史里、当前模板已经是别的镜像
    /// ⇒ 它是「跑过、被换下去了」，不是「还没应用」。这条判据存在的理由
    /// 是拉取端跑在被滚动的部署里：每成功一次判官自己被换掉，换下去的那
    /// 张镜像留在历史里，而台账里那条候选只要不是终态，下一轮 poll 就会
    /// 把主线刚滚上来的新版本倒回这张旧镜像。
    #[test]
    fn a_candidate_image_still_in_the_replica_history_was_superseded_not_absent() {
        let raw = rs_doc(&[
            (
                "cogneva",
                "history1",
                "registry/cogneva:promote-change-ledger-abc",
            ),
            ("cogneva", "history2", "registry/cogneva:main-922a8cf8b9a3"),
        ]);
        assert!(rs_history_holds_image(
            &raw,
            "cogneva",
            "app",
            "registry/cogneva:promote-change-ledger-abc"
        ));
    }

    /// 另一个部署的历史不是本部署的历史：`cogneva-evolution` 名下的
    /// ReplicaSet 带着同一张镜像，不构成本部署「已经跑过」的证据。
    #[test]
    fn another_deployments_replica_does_not_count_as_this_deployments_history() {
        let raw = rs_doc(&[(
            "cogneva-evolution",
            "history1",
            "registry/cogneva:promote-change-ledger-abc",
        )]);
        assert!(!rs_history_holds_image(
            &raw,
            "cogneva",
            "app",
            "registry/cogneva:promote-change-ledger-abc"
        ));
    }

    /// 读不懂的输出不结案：解析失败退回原来的行为（当作尚未应用），
    /// 而不是凭一次读失败把候选记成已晋级。
    #[test]
    fn an_unreadable_replica_list_does_not_close_the_candidate() {
        assert!(!rs_history_holds_image(
            "not json",
            "cogneva",
            "app",
            "registry/cogneva:x"
        ));
        assert!(!rs_history_holds_image(
            r#"{"items": []}"#,
            "cogneva",
            "app",
            "registry/cogneva:x"
        ));
    }

    /// 拉取失败不是「这个版本坏」：registry 此刻在重启也会写成 `ErrImagePull`，
    /// 宽限期内把它判死，undo 掉的是一份完好的版本。滚动侧为这件事写过一段
    /// 实测（一次 support apply 让 registry 与四个后端一起重启，目标 Pod 四秒后
    /// 被判版本类失败）。金丝雀这一侧原先是另抄的五词清单，两个拉取类的词也在
    /// 里面——这条断言就是那次分叉的钉子。
    #[test]
    fn an_image_pull_failure_inside_the_grace_is_not_a_canary_fault() {
        for reason in crate::mainline_rollout::IMAGE_PULL_WAITING_REASONS {
            let line = format!("0 false {reason}");
            assert_eq!(
                canary_pod_verdict(&line, true),
                None,
                "{reason} 是拉取失败，不是版本坏：宽限期内不判死"
            );
            // 宽限期过了仍不是 ready，那就是真病了——判据不会因此放过一个永远
            // 拉不到镜像的版本。
            assert!(
                canary_pod_verdict(&line, false).is_some(),
                "{reason} 在宽限期后仍不对就是判败"
            );
        }
    }

    /// 无自救可能的等待态不等宽限期：出现即判败。
    #[test]
    fn a_waiting_state_that_never_heals_is_fatal_even_inside_the_grace() {
        for reason in crate::mainline_deployer::FATAL_WAITING_REASONS {
            let line = format!("0 false {reason}");
            let verdict = canary_pod_verdict(&line, true).expect("判死");
            assert!(
                verdict.contains(reason),
                "判词要点名是哪种等待态：{verdict}"
            );
        }
    }

    /// 宽限期必须短于看护期。宽限覆盖整段看护时 `allow_pending` 恒为真，
    /// 金丝雀就不再做 readiness 判断，而拉取失败不在判死的词表里——一个永远
    /// 拉不到镜像的版本会一路绿灯。默认 600 秒算 150 秒，碰不到上界；只有把
    /// 那个 knob 调到 120 秒以内才会碰到，所以这条界要在没有集群时钉住。
    #[test]
    fn the_grace_never_covers_the_whole_watch() {
        for watch in [1u64, 30, 60, 90, 120, 300, 600, 3600] {
            let grace = canary_grace(watch);
            assert!(
                grace < Duration::from_secs(watch),
                "watch={watch} 的宽限是 {grace:?}：整段看护都在宽限里，金丝雀一次 readiness 判断都不做"
            );
        }
        // 上界不该改变大窗口下的量纲。
        assert_eq!(canary_grace(600), Duration::from_secs(150));
        assert_eq!(canary_grace(3600), Duration::from_secs(900));
    }

    /// 金丝雀的第一步必须问 kubectl 一个它有的动词。
    ///
    /// 写成 `change` 的那一版在真集群上让每一次候选都失败：CLI 不认识这个词，
    /// 把它当插件名去找，再拒掉前置于它的 `-n`。失败行读起来是参数顺序的问题，
    /// 而集群上什么都没发生——所以要在没有集群的时候把动词钉死。
    ///
    /// 词表是 kubectl 自己的命令集，写在这里而不是从代码里反推：这份清单的用途
    /// 正是判"代码里的那个词在不在 kubectl 里"，反推就永远相等。
    #[test]
    fn the_canary_strategy_patch_asks_a_verb_kubectl_has() {
        const KUBECTL_COMMANDS: &[&str] = &[
            "annotate",
            "apply",
            "auth",
            "autoscale",
            "certificate",
            "cluster-info",
            "completion",
            "config",
            "cordon",
            "cp",
            "create",
            "debug",
            "delete",
            "describe",
            "diff",
            "drain",
            "edit",
            "events",
            "exec",
            "explain",
            "expose",
            "get",
            "kustomize",
            "label",
            "logs",
            "options",
            "patch",
            "plugin",
            "port-forward",
            "proxy",
            "replace",
            "rollout",
            "run",
            "scale",
            "set",
            "taint",
            "top",
            "uncordon",
            "version",
            "wait",
        ];
        let args = canary_strategy_patch_args("cogneva", "cogneva");
        // `kubectl <全局标志> <动词> …`：这里的全局标志只有 `-n <命名空间>`，
        // 所以动词落在第三个词上。按位置取而不是找"第一个非标志词"——那个词是
        // 命名空间的取值，取到它会得到一个永远不在词表里的名字。
        assert_eq!(args.first().copied(), Some("-n"), "{args:?}");
        let verb = args.get(2).copied().unwrap_or("");
        assert!(
            KUBECTL_COMMANDS.contains(&verb),
            "金丝雀第一步用的动词是 {verb:?}，kubectl 没有这个命令：{args:?}"
        );
        // 命名空间、动作、被改的对象都要对得上，否则动词对了也改错了地方。
        assert_eq!(
            args,
            vec![
                "-n",
                "cogneva",
                "patch",
                "deployment",
                "cogneva",
                "--type",
                "merge",
                "-p",
                r#"{"spec":{"strategy":{"rollingUpdate":{"maxSurge":1,"maxUnavailable":0}}}}"#,
            ]
        );
    }

    /// 重启次数与 ready 是另外两条界，与那张词表无关。
    #[test]
    fn restarts_and_readiness_are_judged_on_their_own_bounds() {
        assert!(canary_pod_verdict("2 true ", false).is_some());
        assert_eq!(canary_pod_verdict("1 true ", false), None);
        assert!(canary_pod_verdict("0 false ", false).is_some());
        assert_eq!(canary_pod_verdict("0 false ", true), None);
        assert_eq!(canary_pod_verdict("0 true ", false), None);
    }

    /// 灰度判据瞎了那一行，必须自己说出该谁动。它不是规则库里的规则，没有配置
    /// 可以申报面，所以这一格只能在代码里，且只能由这条断言看着——删掉那一行
    /// 标签，行照写、照 firing，只是天亮时没人被叫。
    #[test]
    fn the_canary_blindness_row_names_the_face_that_acts_on_it() {
        let labels = blindness_labels("prod", "latency", "no_reading", 3);
        assert_eq!(
            labels
                .get(cog_core::contract::alerts::ALERT_FACE_LABEL)
                .and_then(|v| v.as_str()),
            Some("CI/构建/部署"),
        );
        // 面只加一格，其余标签照旧：把它写成替换而不是追加，读「哪个 gate 瞎了」的人
        // 会在补面的同一笔里丢掉 gate。
        assert_eq!(labels.get("gate").and_then(|v| v.as_str()), Some("latency"));
        assert_eq!(labels.get("cluster").and_then(|v| v.as_str()), Some("prod"));
        assert_eq!(
            labels.get(crate::LABEL_TICKS).and_then(|v| v.as_u64()),
            Some(3)
        );
    }

    /// 窗口求和语义下的错误率，就是改造前的「值本身相除」。
    fn windowed_rate(signals: CanarySignals) -> Option<f64> {
        error_rate(signals, signals, CounterSemantics::Windowed, f64::INFINITY).ok()
    }

    /// 正文取自网关 `/metrics` 的真实输出形态：延迟以毫秒记在
    /// `http_request_duration_ms` 下，且是累积桶而非预先算好的分位线。
    #[test]
    fn parses_error_rate_and_p99_from_gateway_body() {
        let first = "\
# TYPE http_requests_total counter
http_requests_total{endpoint=\"/api/v1/tasks\",method=\"POST\",status=\"201\"} 0
";
        let second = "\
# TYPE http_requests_total counter
http_requests_total{endpoint=\"/api/v1/tasks\",method=\"POST\",status=\"201\"} 90
http_requests_total{endpoint=\"/api/v1/tasks\",method=\"POST\",status=\"500\"} 10
# TYPE http_request_duration_ms histogram
http_request_duration_ms_bucket{endpoint=\"/api/v1/tasks\",method=\"POST\",le=\"100\"} 99
http_request_duration_ms_bucket{endpoint=\"/api/v1/tasks\",method=\"POST\",le=\"+Inf\"} 100
http_request_duration_ms_sum{endpoint=\"/api/v1/tasks\",method=\"POST\"} 12345.6
http_request_duration_ms_count{endpoint=\"/api/v1/tasks\",method=\"POST\"} 100
";
        let (_, _, earlier) = parse_prometheus_signals(first);
        let (signals, _, later) = parse_prometheus_signals(second);
        let rate = windowed_rate(signals).expect("有请求就有速率");
        assert!((rate - 0.1).abs() < 1e-9, "error_rate={rate}");
        // 99 分位落在 le=100 这条桶的上界上：这一段的观测都 ≤100ms。
        assert_eq!(p99_between(&earlier, &later), LatencyRead::Measured(100.0));
    }

    /// 分母是全部请求：5xx 既算错误也算请求。把它剔出分母会让错误率虚高，
    /// 拿虚高的数字去卡回归阈值，好版本会被判成坏版本。
    #[test]
    fn error_rate_counts_failures_in_the_denominator_too() {
        let body = "\
http_requests_total{endpoint=\"/a\",method=\"GET\",status=\"200\"} 100
http_requests_total{endpoint=\"/a\",method=\"GET\",status=\"503\"} 100
";
        let (signals, _, _) = parse_prometheus_signals(body);
        let rate = windowed_rate(signals).expect("有请求就有速率");
        assert!((rate - 0.5).abs() < 1e-9, "error_rate={rate}");
    }

    /// 探针与抓取器的序列不进分母，也不进 p99。它们的量级压过业务流量，留在
    /// 分母里会把错误率稀释到接近 0，闸门 `err > base_err * multiplier && err > 0.01`
    /// 就永远不成立——判据结构性失效，而不是判成通过。
    #[test]
    fn infra_series_stay_out_of_the_error_rate() {
        let body = "\
http_requests_total{endpoint=\"/health/live\",method=\"GET\",status=\"200\"} 100000
http_requests_total{endpoint=\"/health/ready\",method=\"GET\",status=\"200\"} 100000
http_requests_total{endpoint=\"/metrics\",method=\"GET\",status=\"200\"} 100000
http_requests_total{endpoint=\"/api/v1/tasks\",method=\"POST\",status=\"201\"} 90
http_requests_total{endpoint=\"/api/v1/tasks\",method=\"POST\",status=\"500\"} 10
http_request_duration_ms_bucket{endpoint=\"/health/live\",method=\"GET\",le=\"1\"} 100
http_request_duration_ms_bucket{endpoint=\"/health/live\",method=\"GET\",le=\"+Inf\"} 100
http_request_duration_ms_bucket{endpoint=\"/api/v1/tasks\",method=\"POST\",le=\"100\"} 99
http_request_duration_ms_bucket{endpoint=\"/api/v1/tasks\",method=\"POST\",le=\"+Inf\"} 100
";
        let (signals, _, hist) = parse_prometheus_signals(body);
        let rate = windowed_rate(signals).expect("有请求就有速率");
        assert!((rate - 0.1).abs() < 1e-9, "error_rate={rate}");
        // 探针的 1ms 系列被滤掉，剩下的最差一条是业务端点的 100ms。
        assert_eq!(
            p99_between(&HistogramSnapshot::default(), &hist),
            LatencyRead::Measured(100.0)
        );
    }

    /// 多序列各有一条 p99 时取最差的那条，结论不随正文行序变化。
    #[test]
    fn p99_is_the_worst_endpoint_regardless_of_line_order() {
        let body = "\
http_request_duration_ms_bucket{endpoint=\"/c\",le=\"+Inf\"} 100
http_request_duration_ms_bucket{endpoint=\"/b\",le=\"900\"} 99
http_request_duration_ms_bucket{endpoint=\"/a\",le=\"+Inf\"} 100
http_request_duration_ms_bucket{endpoint=\"/b\",le=\"+Inf\"} 100
http_request_duration_ms_bucket{endpoint=\"/a\",le=\"1\"} 99
http_request_duration_ms_bucket{endpoint=\"/c\",le=\"120\"} 99
";
        let (_, _, hist) = parse_prometheus_signals(body);
        assert_eq!(
            p99_between(&HistogramSnapshot::default(), &hist),
            LatencyRead::Measured(900.0)
        );
    }

    /// 两点之间没有新观测就没有 p99：累积量相同即增量为零，读作「窗口内没有观测」。
    /// 拿一份整段进程历史的累积量当窗口读数，会让金丝雀整轮看不到任何变化。
    #[test]
    fn unchanged_snapshots_carry_no_p99_evidence() {
        let body = "\
http_request_duration_ms_bucket{endpoint=\"/a\",le=\"100\"} 99
http_request_duration_ms_bucket{endpoint=\"/a\",le=\"+Inf\"} 100
";
        let (_, _, hist) = parse_prometheus_signals(body);
        assert_eq!(p99_between(&hist, &hist), LatencyRead::NoObservations);
    }

    /// p99 缺失时读作「没有证据」，而不是读作 0——把「读不到」当成「延迟很好」
    /// 写进结论，闸门就会对一次真正的回归放行。
    #[test]
    fn missing_p99_reads_no_evidence() {
        let body = "# TYPE http_requests_total counter\nhttp_requests_total{status=\"200\"} 5\n";
        let (signals, _, hist) = parse_prometheus_signals(body);
        assert_eq!(windowed_rate(signals), Some(0.0));
        assert_eq!(
            p99_between(&hist, &HistogramSnapshot::default()),
            LatencyRead::NoSeries
        );
    }

    /// 三种「读不到」是三个不同的事实，各自要有自己的词。
    ///
    /// 合成一句话会让它们互相冒充：正文里根本没有这条序列（这一版一生没服务过被
    /// 计时的请求）、序列在但这段窗口没有观测（没有流量到达被观测的副本）、正文
    /// 不是一份能读的直方图。「候选根本不接流量」正是最该被看见的那一种，不能被
    /// 另外两种盖成同一句话。
    #[test]
    fn the_three_ways_of_having_no_p99_read_differently() {
        // 这一版从来没有过这条序列。
        let no_series = p99_between(&HistogramSnapshot::default(), &HistogramSnapshot::default());
        // 序列在，但这段窗口里一个观测都没有。
        let mut quiet = HistogramSnapshot::default();
        quiet.series.insert(
            "endpoint=\"/a\"".to_string(),
            vec![(100.0, 99), (f64::INFINITY, 100)],
        );
        let no_observations = p99_between(&quiet, &quiet);
        // 正文里有桶，但收尾的不是 `+Inf` 桶，读不出分位数。
        let mut unfinishable = HistogramSnapshot::default();
        unfinishable
            .series
            .insert("endpoint=\"/a\"".to_string(), vec![(100.0, 99)]);
        let malformed = p99_between(&HistogramSnapshot::default(), &unfinishable);

        assert_eq!(no_series, LatencyRead::NoSeries);
        assert_eq!(no_observations, LatencyRead::NoObservations);
        assert_eq!(malformed, LatencyRead::Malformed);
        let labels = [
            no_series.label(),
            no_observations.label(),
            malformed.label(),
        ];
        for (i, a) in labels.iter().enumerate() {
            assert!(!matches!(a, &"measured"), "读不到不能读成通过：{a:?}");
            for b in labels.iter().skip(i + 1) {
                assert_ne!(a, b, "三种缺口不能用同一个词");
            }
        }
    }

    /// 序列在两个观测点之间重启过（计数下降）时，差值不是这一段窗口的观测数：
    /// 跳过这条序列。这与「窗口内没有观测」是两件事——前者说明这一读不是一段
    /// 连续历史，后者说明这段时间没有流量。
    #[test]
    fn a_restarted_series_reads_as_restarted_not_quiet() {
        let mut earlier = HistogramSnapshot::default();
        earlier.series.insert(
            "endpoint=\"/a\"".to_string(),
            vec![(100.0, 10), (f64::INFINITY, 10)],
        );
        let mut later = HistogramSnapshot::default();
        later.series.insert(
            "endpoint=\"/a\"".to_string(),
            vec![(100.0, 3), (f64::INFINITY, 3)],
        );
        assert_eq!(p99_between(&earlier, &later), LatencyRead::Restarted);
        assert_ne!(
            LatencyRead::Restarted.label(),
            LatencyRead::NoObservations.label()
        );
    }

    /// 序列在两个观测点之间重启过（计数下降）时，差值不是这一段窗口的观测数：
    /// 跳过这条序列，不把负增量夹成 0 —— 夹零会破坏桶的单调性，而分位数插值
    /// 依赖的正是它。
    #[test]
    fn a_restarted_series_yields_no_delta() {
        let earlier = vec![(100.0, 10u64), (f64::INFINITY, 10u64)];
        let later = vec![(100.0, 3u64), (f64::INFINITY, 3u64)];
        assert_eq!(delta_buckets(&earlier, &later), None);
    }

    /// 分位数在桶内插值，与 Prometheus 的 `histogram_quantile` 同法：名次落在
    /// 相邻两条桶界之间时，按落在桶内的比例线性取值。
    #[test]
    fn quantile_interpolates_within_the_bucket() {
        let buckets = vec![(256.0, 90u64), (512.0, 100u64), (f64::INFINITY, 100u64)];
        // 名次 99 落在 (256, 512] 这条桶内，桶里 10 个观测，第 9 个：0.9。
        let q = quantile_from_buckets(&buckets, 0.99).expect("有 +Inf 桶就能插值");
        assert!((q - (256.0 + (512.0 - 256.0) * 0.9)).abs() < 1e-9, "q={q}");
    }

    /// 名次落在 `+Inf` 桶里时只能说「不低于最后一个有限上界」，不能编出一个
    /// 具体的毫秒数。
    #[test]
    fn quantile_landing_in_the_overflow_bucket_reports_the_last_finite_bound() {
        let buckets = vec![(100.0, 50u64), (f64::INFINITY, 100u64)];
        assert_eq!(quantile_from_buckets(&buckets, 0.99), Some(100.0));
    }

    #[test]
    fn parse_tag_message_full() {
        // 历史 tag：只有散文 `eval=`，判词要从散文前导词兜出来（升级窗口的兼容路径）。
        let (p, l, e) = parse_tag_message("change_id=p-1\nlevel=l1_rollout\neval=Adopt z=2.0");
        assert_eq!(p.as_deref(), Some("p-1"));
        assert_eq!(l.as_deref(), Some("l1_rollout"));
        let report = e.expect("a legacy prose lead yields a typed verdict");
        assert_eq!(report.verdict, cog_core::EvalVerdict::Adopt);
        assert_eq!(report.summary, "Adopt z=2.0");
    }

    #[test]
    fn parse_tag_message_prefers_the_typed_token() {
        // 新版 tag：结构化判词行优先，散文只是给人看的。
        let (_p, _l, e) = parse_tag_message(
            "change_id=p-2\nlevel=l1_rollout\neval_verdict=reject\neval=Reject z=-1.2 uplift -8%",
        );
        let report = e.expect("the token line yields the verdict");
        assert_eq!(report.verdict, cog_core::EvalVerdict::Reject);
        assert!(report.verdict.blocks_promotion());
        assert_eq!(report.summary, "Reject z=-1.2 uplift -8%");
    }

    #[test]
    fn parse_tag_message_eval_none_becomes_none() {
        let (_p, _l, e) = parse_tag_message("change_id=p-1\nlevel=l0_config\neval=none");
        assert!(e.is_none());
    }

    #[test]
    fn parse_tag_message_missing_fields() {
        let (p, l, _e) = parse_tag_message("some random message");
        assert!(p.is_none());
        assert!(l.is_none());
    }

    pub(super) async fn git(dir: &Path, args: &[&str]) -> String {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// 端到端（git 层）：publisher 推、puller 拉，候选解析正确。
    #[tokio::test]
    async fn puller_discovers_published_candidate() {
        crate::test_support::declare_cluster_registry();
        let central = tempfile::tempdir().unwrap();
        git(central.path(), &["init", "--bare"]).await;

        let work = tempfile::tempdir().unwrap();
        git(work.path(), &["init"]).await;
        git(work.path(), &["config", "user.email", "t@t.com"]).await;
        git(work.path(), &["config", "user.name", "T"]).await;
        tokio::fs::write(work.path().join("lib.rs"), "fn v1() {}\n")
            .await
            .unwrap();
        git(work.path(), &["add", "."]).await;
        git(work.path(), &["commit", "-m", "initial"]).await;

        // L1 晋级会打 overlay 镜像：staged 二进制桩 + 假构建器（不真跑 buildah）。
        std::fs::write(work.path().join("cogneva"), b"staged-binary").unwrap();
        let fake_builder = crate::test_support::write_executable(
            work.path(),
            "fake-buildah",
            "#!/bin/sh\nexit 0\n",
        );

        // publisher 推。
        let publisher = crate::GitOpsPublisher::new(
            GitOpsConfig {
                repo_url: central.path().to_string_lossy().to_string(),
                builder_bin: fake_builder.to_string_lossy().into_owned(),
                ..Default::default()
            },
            work.path(),
            work.path(),
        );
        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "p-42".into(),
            description: "test".into(),
            content: String::new(),
            status: crate::types::EvolutionStatus::Active,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };
        crate::PromotionChannel::publish_rollout(&publisher, &change)
            .await
            .unwrap();

        // puller 拉。
        let pull_dir = tempfile::tempdir().unwrap();
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                repo_url: central.path().to_string_lossy().to_string(),
                work_dir: pull_dir.path().join("repo").to_string_lossy().to_string(),
                ..Default::default()
            },
            ledger,
            "cluster-b".into(),
        );

        puller.sync_repo().await.unwrap();
        let candidate = puller.candidate_at_head().await.unwrap().unwrap();
        assert_eq!(candidate.change_id, "p-42");
        assert_eq!(candidate.level, "l1_rollout");
    }

    #[tokio::test]
    async fn puller_without_promote_tag_returns_none() {
        let central = tempfile::tempdir().unwrap();
        git(central.path(), &["init", "--bare"]).await;
        let work = tempfile::tempdir().unwrap();
        git(work.path(), &["init"]).await;
        git(work.path(), &["config", "user.email", "t@t.com"]).await;
        git(work.path(), &["config", "user.name", "T"]).await;
        tokio::fs::write(work.path().join("lib.rs"), "fn v1() {}\n")
            .await
            .unwrap();
        git(work.path(), &["add", "."]).await;
        git(work.path(), &["commit", "-m", "initial"]).await;
        git(
            work.path(),
            &[
                "push",
                &central.path().to_string_lossy(),
                "HEAD:evolution-release",
            ],
        )
        .await;

        let pull_dir = tempfile::tempdir().unwrap();
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                repo_url: central.path().to_string_lossy().to_string(),
                work_dir: pull_dir.path().join("repo").to_string_lossy().to_string(),
                ..Default::default()
            },
            ledger,
            "cluster-b".into(),
        );
        puller.sync_repo().await.unwrap();
        assert!(puller.candidate_at_head().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn already_processed_is_idempotent() {
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let now = chrono::Utc::now();
        ledger
            .record(PromotionRecord {
                id: "r1".into(),
                change_id: "p-1".into(),
                level: "l1_rollout".into(),
                gate_kind: None,
                decision_reason: "test".into(),
                cluster: "cluster-b".into(),
                status: PromotionStatus::Promoted,
                outcome: "ok".into(),
                eval_summary: None,
                created_at: now,
                updated_at: now,
            })
            .await
            .unwrap();
        let puller = GitOpsPuller::new(GitOpsConfig::default(), ledger, "cluster-b".into());
        assert!(puller.already_processed("p-1").await.unwrap());
        // 不同集群不算处理过（各集群各自晋级）。
        let puller_c = GitOpsPuller::new(
            GitOpsConfig::default(),
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "cluster-c".into(),
        );
        assert!(!puller_c.already_processed("p-1").await.unwrap());
    }

    /// 成功过之后，后来的记录再多也不能把这个候选重新算成"没做过"——无论是别的
    /// change 的行，还是它自己重试出来的失败行。
    ///
    /// 这个判据曾经按时间取最近 50 行：重试几十次之后，成功那条被后来的一批行
    /// 挤出窗口，于是同一个候选被一遍遍重新金丝雀（2026-11-01 实测：一条成功
    /// 记录 20 分钟后就被挤出，同一个候选一天攒了 233 条失败行，部署被反复换镜像）。
    /// 只按 change 取还不够——它自己的失败行照样能把它挤出去，所以这一族用例里
    /// 噪音用的是**同一个 change**。
    #[tokio::test]
    async fn a_processed_change_stays_processed_after_its_own_retries_outnumber_any_window() {
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let now = chrono::Utc::now();
        let row = |id: &str, change: &str, status, at| PromotionRecord {
            id: id.into(),
            change_id: change.into(),
            level: "l1_rollout".into(),
            gate_kind: None,
            decision_reason: "test".into(),
            cluster: "cluster-b".into(),
            status,
            outcome: "ok".into(),
            eval_summary: None,
            created_at: at,
            updated_at: at,
        };
        ledger
            .record(row(
                "done",
                "p-done",
                PromotionStatus::Promoted,
                now - chrono::Duration::seconds(3600),
            ))
            .await
            .unwrap();
        // 它自己后来的 80 条失败重试：一条候选一天攒过 233 条，任何定长窗口都拦不住。
        for i in 0..80i64 {
            ledger
                .record(row(
                    &format!("retry-{i}"),
                    "p-done",
                    PromotionStatus::Failed,
                    now - chrono::Duration::seconds(600) + chrono::Duration::seconds(i),
                ))
                .await
                .unwrap();
        }
        // 前提：按时间取的窗口里确实已经看不到那条成功了，否则这条用例什么都没测。
        let window = ledger.recent(50).await.unwrap();
        assert!(
            !window
                .iter()
                .any(|r| r.change_id == "p-done" && r.status == PromotionStatus::Promoted),
            "the success row has to be out of the time window for this case to mean anything"
        );

        let puller = GitOpsPuller::new(GitOpsConfig::default(), ledger, "cluster-b".into());
        assert!(
            puller.already_processed("p-done").await.unwrap(),
            "a retired promotion must not look new just because its own retries recorded rows \
             after it"
        );
    }

    fn test_puller() -> GitOpsPuller {
        GitOpsPuller::new(
            GitOpsConfig::default(),
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "c".into(),
        )
    }

    /// 一轮失败的 poll 必须在读数上留下痕迹。
    ///
    /// 这就是「拉取端活着但每轮都失败」与「集群无事可拉」的唯一分界：循环的
    /// beat 照常盖章，所以别的读数看不出差别。仓库路径不存在时 poll 必失败，
    /// 而结局写在 [`GitOpsPuller::poll_once`] 这层薄壳里，因此驱动一次真的失败
    /// 就足以断言失败面存在——不用构造金丝雀，也不用真的连一个远端。
    #[tokio::test]
    async fn a_failed_poll_leaves_a_failure_reading() {
        use cog_core::MetricsBackend as _;
        let tmp = tempfile::tempdir().unwrap();
        let mb = std::sync::Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                repo_url: tmp.path().join("no-such-bare-repo").display().to_string(),
                work_dir: tmp.path().join("checkout").display().to_string(),
                ..GitOpsConfig::default()
            },
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "cluster-x".into(),
        )
        .with_metrics(Some(
            std::sync::Arc::clone(&mb) as std::sync::Arc<dyn cog_core::MetricsBackend>
        ));

        assert!(
            puller.poll_once().await.is_err(),
            "仓库够不着时这一轮必须算失败"
        );

        let samples = mb
            .query_gauge_latest(cog_core::metric_names::GITOPS_PULL_FAILED.as_str())
            .await
            .unwrap();
        let sample = samples
            .iter()
            .find(|s| s.labels.get(CLUSTER_LABEL).map(String::as_str) == Some("cluster-x"))
            .unwrap_or_else(|| panic!("失败的一轮没有留下读数：{samples:?}"));
        assert_eq!(sample.value, 1.0, "失败的一轮必须写 1");
    }

    /// Records every alert drive as (condition, dedup key, message).
    #[derive(Default)]
    struct RecordingSink {
        calls: std::sync::Mutex<Vec<(bool, String, String)>>,
    }

    impl RecordingSink {
        fn take(&self) -> Vec<(bool, String, String)> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    #[async_trait::async_trait]
    impl cog_core::PersistentAlertSink for RecordingSink {
        async fn set_persistent_alert(
            &self,
            condition: bool,
            draft: &cog_core::PersistentAlertDraft,
        ) -> Result<cog_core::AlertTransition, String> {
            self.calls.lock().unwrap().push((
                condition,
                draft.dedup_key.clone(),
                draft.message.clone(),
            ));
            Ok(if condition {
                cog_core::AlertTransition::Fired
            } else {
                cog_core::AlertTransition::Resolved
            })
        }
        async fn firing_key_for_rule(&self, _rule: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        async fn list_active_persistent_alerts(
            &self,
            _rule_prefix: &str,
            _limit: i64,
        ) -> Vec<cog_core::PersistedAlert> {
            Vec::new()
        }
    }

    fn signals(errors: f64, requests: f64) -> CanarySignals {
        CanarySignals { errors, requests }
    }

    /// 一侧的一读。桶给空：本侧窗口内的分位数就由当前读数的桶单独决定，
    /// 便于把某一条判据单独拎出来看。
    fn side(semantics: CounterSemantics, signals: CanarySignals) -> SideRead {
        SideRead {
            pods: "10.0.0.1".to_string(),
            semantics,
            signals,
            hist: HistogramSnapshot::default(),
        }
    }

    /// 两侧同拍的一对参考点。
    fn window_of(
        semantics: CounterSemantics,
        old: CanarySignals,
        new: CanarySignals,
    ) -> CanaryWindow {
        CanaryWindow {
            old: side(semantics, old),
            new: side(semantics, new),
        }
    }

    /// 一段窗口里的桶差：一条序列，`buckets` 按上界升序给出。
    fn histogram(series: &str, buckets: &[(f64, u64)]) -> HistogramSnapshot {
        let mut hist = HistogramSnapshot::default();
        hist.series.insert(series.to_string(), buckets.to_vec());
        hist
    }

    /// 窗口内恰好 100 个观测、99 分位精确落在 `bound` 上的两个计数点。
    ///
    /// 参考点这一序列还没有观测，此刻 99 个 ≤ `bound`、共 100 个：桶差里名次 99
    /// 落在 `bound` 这条桶的最右端，插值系数正好是 1，读出来就是 `bound` 本身。
    fn p99_points(bound: f64) -> (HistogramSnapshot, HistogramSnapshot) {
        (
            histogram("endpoint=\"/a\"", &[(bound, 0), (f64::INFINITY, 0)]),
            histogram("endpoint=\"/a\"", &[(bound, 99), (f64::INFINITY, 100)]),
        )
    }

    /// 跑一拍阈值比对，返回结局与这一拍记下的判据覆盖。
    fn one_tick(
        puller: &GitOpsPuller,
        window: &CanaryWindow,
        old: &SideRead,
        new: &SideRead,
    ) -> (SFResult<()>, GateCoverage) {
        let mut coverage = GateCoverage::default();
        let result = puller.compare_metrics(window, old, new, &mut coverage);
        (result, coverage)
    }

    /// 配置里的 `localhost` 读作「每个 Pod 自己的端点」，套到被观测的副本上
    /// 时只换 host，scheme、端口、路径都照配置走。
    #[test]
    fn metrics_url_takes_the_observed_pods_host() {
        assert_eq!(
            metrics_url_for_pod("http://localhost:8080/metrics", "10.42.0.7").as_deref(),
            Some("http://10.42.0.7:8080/metrics")
        );
        // 非默认端口与带子路径的地址同样只换 host。
        assert_eq!(
            metrics_url_for_pod("https://localhost:9091/probe/metrics", "10.42.0.9").as_deref(),
            Some("https://10.42.0.9:9091/probe/metrics")
        );
        // 配置里没有端口时不留孤零零的冒号。
        assert_eq!(
            metrics_url_for_pod("http://localhost/metrics", "10.42.0.8").as_deref(),
            Some("http://10.42.0.8/metrics")
        );
        // 配置里没有路径时补根路径。
        assert_eq!(
            metrics_url_for_pod("http://localhost:8080", "10.42.0.8").as_deref(),
            Some("http://10.42.0.8:8080/")
        );
        // IPv6 字面量要带方括号，否则拼出来的 authority 解析不了。
        assert_eq!(
            metrics_url_for_pod("http://localhost:8080/metrics", "fd00::1").as_deref(),
            Some("http://[fd00::1]:8080/metrics")
        );
        // 形态不对就不猜地址，这一轮不抓。
        assert_eq!(
            metrics_url_for_pod("localhost:8080/metrics", "10.42.0.7"),
            None
        );
    }

    /// 副本按「滚动前是否已在跑」分成旧组与新组：新组才是候选，判据要打在
    /// 它身上。还没有 IP 的副本不进任何一组——它是还在拉镜像的候选，不是证据。
    #[tokio::test]
    async fn canary_splits_replicas_by_whether_they_preceded_the_rollout() {
        let dir = tempfile::tempdir().unwrap();
        let kubectl = crate::test_support::write_executable(
            dir.path(),
            "kubectl",
            "#!/bin/sh\nprintf 'cogneva-old 10.42.0.5\\ncogneva-new 10.42.0.6\\ncogneva-starting \\n'\n",
        );
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                kubectl_bin: kubectl.to_string_lossy().into_owned(),
                namespace: "cogneva".into(),
                deployment: "cogneva".into(),
                ..Default::default()
            },
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "c".into(),
        );

        // 滚动前的名单就是当下在跑的全部副本，含还没拿到 IP 的那个
        // （它的名字仍然出现，否则滚动后它会被误当成候选）。
        assert_eq!(
            puller.pre_rollout_pods().await.unwrap(),
            [
                "cogneva-old".to_string(),
                "cogneva-new".to_string(),
                "cogneva-starting".to_string()
            ]
            .into_iter()
            .collect()
        );

        let pre: HashSet<String> = ["cogneva-old".to_string()].into_iter().collect();
        let (old, new) = puller.canary_pod_groups(&pre).await.unwrap();
        assert_eq!(old, vec!["10.42.0.5"]);
        // 候选是滚动后才出现的那个；还没拿到 IP 的不算候选。
        assert_eq!(new, vec!["10.42.0.6"]);
    }

    /// 滚动前名单里的副本一个都没抓到时，不能退化成"什么都算候选"——
    /// 那会把旧副本当成候选去比，重演自比自。
    #[tokio::test]
    async fn canary_with_empty_pre_rollout_set_has_no_baseline_group() {
        let dir = tempfile::tempdir().unwrap();
        let kubectl = crate::test_support::write_executable(
            dir.path(),
            "kubectl",
            "#!/bin/sh\nprintf 'cogneva-old 10.42.0.5\\n'\n",
        );
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                kubectl_bin: kubectl.to_string_lossy().into_owned(),
                namespace: "cogneva".into(),
                deployment: "cogneva".into(),
                ..Default::default()
            },
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "c".into(),
        );
        // 空名单（列举失败时也走这条）：唯一在跑的副本被当成候选而不是旧组，
        // 于是基线取不到、指标闸门整轮跳过，而不是拿它跟自己比。
        let (old, new) = puller.canary_pod_groups(&HashSet::new()).await.unwrap();
        assert!(old.is_empty());
        assert_eq!(new, vec!["10.42.0.5"]);
    }

    /// 窗口求和语义下的阈值行为与拆分前一致：正文仍是旧版形态时，
    /// 看护判据不能因为这次改造而变宽或变严。
    #[test]
    fn windowed_semantics_keeps_the_existing_thresholds() {
        let puller = test_puller();
        let windowed = CounterSemantics::Windowed;
        let (base_before, base_now) = p99_points(100.0);
        let (_, at_120) = p99_points(120.0);
        let (_, at_125) = p99_points(125.0);
        let (_, at_140) = p99_points(140.0);
        // 旧版本这一侧：这段窗口内的 99 分位是 100ms。
        let mut w = window_of(windowed, signals(2.0, 100.0), signals(2.0, 100.0));
        w.old.hist = base_before;
        let mut old = side(windowed, signals(2.0, 100.0));
        old.hist = base_now;
        // 窗口语义下错误率只看当前读数，参考点不参与计算。
        // 基线错误率 2%，现 2.5%（1.25x，未超 1.5x）→ 通过。
        let mut new = side(windowed, signals(2.5, 100.0));
        new.hist = at_120.clone();
        assert!(one_tick(&puller, &w, &old, &new).0.is_ok());
        // 现 4%（2x）→ 回归。
        let mut new = side(windowed, signals(4.0, 100.0));
        new.hist = at_120;
        assert!(one_tick(&puller, &w, &old, &new).0.is_err());
        // 候选 p99 140ms（1.4x > 1.3x）→ 回归。
        let mut new = side(windowed, signals(2.0, 100.0));
        new.hist = at_140;
        assert!(one_tick(&puller, &w, &old, &new).0.is_err());
        // 候选 p99 125ms（1.25x）→ 通过。
        let mut new = side(windowed, signals(2.0, 100.0));
        new.hist = at_125;
        let (result, coverage) = one_tick(&puller, &w, &old, &new);
        assert!(result.is_ok());
        // 两侧都读了数，两条判据都在这一拍给出了结论——覆盖里必须留下这件事。
        assert!(coverage.measured("latency"));
        assert!(coverage.measured("error-rate"));
    }

    /// 累积语义下要比的是**增量**错误率。候选的生命周期比值在这里是 4%，
    /// 远超基线，但这一段窗口内新发生的 200 个请求一个都没错——判成回归就是在
    /// 回滚一个好版本，而闸门本来要盯的正是「这段时间有没有变坏」。
    #[test]
    fn cumulative_semantics_judges_the_delta_not_the_lifetime_ratio() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        // 旧版本在同一段窗口内的增量：1000 个请求错 10 个（1%）。
        let w = window_of(cumulative, signals(5.0, 1_000.0), signals(50.0, 1_000.0));
        let old = side(cumulative, signals(15.0, 2_000.0));
        // 候选这段窗口 200 个新请求零错误。生命周期比值 50/1200 = 4% 高于基线，
        // 但窗口内一个都没错。
        let good = side(cumulative, signals(50.0, 1_200.0));
        assert!(one_tick(&puller, &w, &old, &good).0.is_ok());
        // 增量里真的变坏了：200 个新请求错 20 个（10%）。
        let bad = side(cumulative, signals(70.0, 1_200.0));
        assert!(one_tick(&puller, &w, &old, &bad).0.is_err());
    }

    /// 候选侧速率必须由候选自己的两个点得出。新副本的累积计数器从零起步，
    /// 拿旧版本的累积量当参考点只会得到负增量，闸门整轮哑火。
    #[test]
    fn cumulative_semantics_differences_the_candidates_own_counters() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        // 旧版本这一段窗口 1000 个请求错 10 个（1%）。
        let w = window_of(
            cumulative,
            signals(5.0, 1_000.0),
            // 新副本刚起来：计数器归零。
            signals(0.0, 0.0),
        );
        let old = side(cumulative, signals(15.0, 2_000.0));
        // 500 个请求错 1 个（0.2%），好于基线 → 通过。
        assert!(
            one_tick(&puller, &w, &old, &side(cumulative, signals(1.0, 500.0)))
                .0
                .is_ok()
        );
        // 同一段窗口内错 20 个（4%）→ 回归。基线取的是旧版本的累积量，
        // 若误用它当参考点，这里会算出负增量而静默放过。
        assert!(
            one_tick(&puller, &w, &old, &side(cumulative, signals(20.0, 500.0)))
                .0
                .is_err()
        );
    }

    /// 增量太小时一条 5xx 就能把比值抬到任意高：20 个新请求错 1 个是 5%，
    /// 基线 1% 的 5 倍，据此回滚就是拿噪声当好版本缺陷。样本不足时不判，
    /// 而不是判通过或者判回归。
    #[test]
    fn cumulative_semantics_refuses_to_judge_on_too_few_new_requests() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        let w = window_of(cumulative, signals(10.0, 1_000.0), signals(10.0, 1_000.0));
        let old = side(cumulative, signals(11.0, 2_000.0));
        // 20 个新请求，不足下限（100）：不判，且覆盖里要写清是样本不够，
        // 而不是「测了没回归」。
        let (result, coverage) =
            one_tick(&puller, &w, &old, &side(cumulative, signals(11.0, 1_020.0)));
        assert!(result.is_ok());
        assert_eq!(coverage.outcomes_of("error-rate"), vec!["no-delta x1"]);
        // 增量够大且确实变坏，同一个基线就该判回归——上面那次通过的原因
        // 只能是样本不足，不能是判据根本不看错误率。
        let bad = side(cumulative, signals(60.0, 1_200.0));
        assert!(one_tick(&puller, &w, &old, &bad).0.is_err());
    }

    /// 基线速率取不到时不能拿 0 当基线：那等于「任何超过 1% 的错误率都判回归」，
    /// 好版本会被无差别回滚。没有基线的相对量就没有相对判据。
    #[test]
    fn missing_baseline_rate_does_not_roll_back_a_good_version() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        // 旧版本这一段窗口只多了 10 个请求，不足下限 → 基线速率读不出来。
        let w = window_of(cumulative, signals(10.0, 1_000.0), signals(0.0, 0.0));
        let old = side(cumulative, signals(10.0, 1_010.0));
        let new = side(cumulative, signals(50.0, 1_200.0));
        let (result, coverage) = one_tick(&puller, &w, &old, &new);
        assert!(result.is_ok());
        assert_eq!(coverage.outcomes_of("error-rate"), vec!["no-baseline x1"]);
    }

    /// 换版那一轮正文的语义会从窗口求和切成累积。跨语义相除得到的不是任何
    /// 一版的错误率，所以这次观测不能接着用旧的参考点：整窗作废重取。
    #[test]
    fn a_semantics_change_invalidates_the_whole_window() {
        let windowed = CounterSemantics::Windowed;
        let cumulative = CounterSemantics::Cumulative;
        let w = window_of(windowed, signals(2.0, 100.0), signals(0.0, 0.0));
        // 两侧都还观测着同一组副本、同一套语义 → 窗继续用。
        assert!(w.holds(
            &side(windowed, signals(2.0, 100.0)),
            &side(windowed, signals(9.0, 100.0))
        ));
        // 候选一侧的正文换了语义：这一读与参考点不再是同一段连续历史。
        assert!(!w.holds(
            &side(windowed, signals(2.0, 100.0)),
            &side(cumulative, signals(9.0, 100.0))
        ));
        // 旧版本一侧换了语义同样作废——只重取候选一侧会让两侧的起算点分开。
        assert!(!w.holds(
            &side(cumulative, signals(2.0, 100.0)),
            &side(windowed, signals(9.0, 100.0))
        ));
    }

    /// 两侧语义不同不是「这一读与之前那读不连续」：各自的历史都连续，缺的是一条
    /// 能同时解释两侧的读法。整窗重取治不了它（下一拍还是不同，只会一直重取），
    /// 挑一侧的语义去解释另一侧则得到一条错的基线速率。只出口径唯一的结论：
    /// `semantics-mismatch`，且必须有别于其余三种读不到。
    #[test]
    fn two_sides_that_disagree_on_counter_semantics_have_no_shared_reading() {
        let puller = test_puller();
        let windowed = CounterSemantics::Windowed;
        let cumulative = CounterSemantics::Cumulative;
        // 旧组跑旧二进制（窗口求和），候选跑新二进制（累积）。两侧本侧的历史都
        // 是连续的：旧组两点同语义、候选两点也同语义。
        let w = CanaryWindow {
            old: side(windowed, signals(2.0, 100.0)),
            new: side(cumulative, signals(0.0, 0.0)),
        };
        let old = side(windowed, signals(5.0, 200.0));
        let new = side(cumulative, signals(50.0, 1_200.0));
        let (result, coverage) = one_tick(&puller, &w, &old, &new);
        assert!(result.is_ok(), "口径不明不能回滚：{result:?}");
        assert_eq!(
            coverage.outcomes_of("error-rate"),
            vec!["semantics-mismatch x1"]
        );
        // 三种「读不到」加上「读到了」四个词必须互不相同，否则读者分不出是没数据、
        // 缺基线还是口径不明。
        let labels = [
            RateRead::Measured {
                candidate: 0.0,
                baseline: 0.0,
            }
            .label(),
            RateRead::NoDelta(RateMiss::NoTraffic).label(),
            RateRead::NoBaseline(RateMiss::NoTraffic).label(),
            RateRead::SemanticsMismatch {
                old: CounterSemantics::Windowed,
                new: CounterSemantics::Cumulative,
            }
            .label(),
        ];
        let unique: std::collections::BTreeSet<_> = labels.iter().collect();
        assert_eq!(
            unique.len(),
            labels.len(),
            "labels must not collide: {labels:?}"
        );
    }

    /// 窗的「继续用」要求**两侧都**还观测着原样的东西。只重取一侧会让两侧的
    /// 起算点分开，两个分位数随即描述不同长度的时间段。
    #[test]
    fn a_changed_pod_set_invalidates_the_whole_window() {
        let cumulative = CounterSemantics::Cumulative;
        let mut reference = window_of(cumulative, signals(1.0, 100.0), signals(1.0, 100.0));
        reference.old.pods = "10.0.0.1".to_string();
        reference.new.pods = "10.0.0.2".to_string();
        let mut old_same = side(cumulative, signals(1.0, 100.0));
        old_same.pods = "10.0.0.1".to_string();
        let mut new_same = side(cumulative, signals(1.0, 100.0));
        new_same.pods = "10.0.0.2".to_string();
        assert!(reference.holds(&old_same, &new_same));
        let mut moved = side(cumulative, signals(1.0, 100.0));
        moved.pods = "10.0.0.9".to_string();
        assert!(!reference.holds(&moved, &new_same));
        assert!(!reference.holds(&old_same, &moved));
    }

    /// 一拍延迟闸门的结局要说清缺在哪一侧：候选侧读不出数（候选根本没接流量）
    /// 与旧组侧读不出数，是两条不同的结论，都不能长得像通过。
    #[test]
    fn latency_outcome_names_the_side_that_is_missing() {
        let measured = LatencyRead::Measured(100.0);
        let quiet = LatencyRead::NoObservations;
        assert_eq!(latency_outcome(measured, measured), "measured");
        assert_eq!(
            latency_outcome(measured, quiet),
            "no-candidate:no-observations"
        );
        assert_eq!(
            latency_outcome(quiet, measured),
            "no-baseline:no-observations"
        );
        assert_eq!(
            latency_outcome(quiet, quiet),
            "no-baseline:no-observations no-candidate:no-observations"
        );
        // 基线读作 0 时比值判据不存在：任何一次观测都大于 0，比下去等于把
        // 好版本判成回归。这与「基线读不出数」落同一个名字。
        assert_eq!(
            latency_outcome(LatencyRead::Measured(0.0), measured),
            "no-baseline:non-positive"
        );
        for outcome in [
            latency_outcome(measured, quiet),
            latency_outcome(quiet, measured),
            latency_outcome(quiet, quiet),
        ] {
            assert_ne!(outcome, "measured");
        }
    }

    /// 整轮没做指标比对有两种确定性原因（没配地址、滚动前拿不到副本名单），
    /// 都不会产生指标读数。它们既不能长得像「比过了没回归」，也要各自说得出是哪种。
    #[test]
    fn a_roll_without_the_metrics_gates_says_so_in_its_conclusion() {
        let off = GateCoverage {
            pod_checks: 3,
            metrics_off: Some("no metrics endpoint configured"),
            ..Default::default()
        };
        assert!(off.summary().contains("metrics off"));
        assert!(off.summary().contains("no metrics endpoint configured"));
        assert!(!off.summary().contains("latency=measured"));

        let unlisted = GateCoverage {
            metrics_off: Some("pre-rollout pod list unavailable"),
            ..Default::default()
        };
        assert!(unlisted
            .summary()
            .contains("pre-rollout pod list unavailable"));
        assert_ne!(off.summary(), unlisted.summary());

        // 配了地址、名单也有，却整轮没起算过参考点：同样是没证据，但成因不同。
        let no_window = GateCoverage {
            pod_checks: 3,
            no_window: true,
            ..Default::default()
        };
        assert!(no_window.summary().contains("NO-EVIDENCE"));
        assert_ne!(no_window.summary(), off.summary());
    }

    /// 一轮看护的结论必须区分「判据给了读数」与「判据整轮没有证据」，
    /// 并且没有证据时要写清是什么缺口。少了这件事，一次什么都没测到的放行
    /// 会和「延迟与错误率都验过了」在台账上长得一模一样。
    #[test]
    fn gate_coverage_separates_measured_from_no_evidence() {
        let mut measured = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        measured.record("latency", "measured");
        measured.record("error-rate", "measured");
        assert!(measured.measured("latency"));
        assert!(measured.summary().contains("latency=measured"));
        assert!(measured.summary().contains("error-rate=measured"));

        let mut idle = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        idle.record("latency", "no-candidate:no-series");
        idle.record("error-rate", "no-delta");
        assert!(!idle.measured("latency"));
        assert!(idle.summary().contains("latency=NO-EVIDENCE"));
        assert!(idle.summary().contains("no-candidate:no-series x1"));
        assert!(idle.summary().contains("error-rate=NO-EVIDENCE"));
        assert_ne!(measured.summary(), idle.summary());

        // 判据一次都没跑与跑过但没读数，也不是同一件事。
        let not_run = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        assert!(not_run.summary().contains("latency=NO-EVIDENCE[not-run]"));
        assert_ne!(not_run.summary(), idle.summary());

        // 参考点被反复重取也要出现在结论里：那是「一直在换观测对象」。
        let mut flapping = GateCoverage {
            pod_checks: 20,
            window_resets: 7,
            ..Default::default()
        };
        flapping.record("latency", "measured");
        flapping.record("error-rate", "measured");
        assert!(flapping.summary().contains("window-resets=7"));
        assert_ne!(flapping.summary(), measured.summary());
    }

    /// Every kind of missing reading is classified, and classified by an
    /// exhaustive match: adding a new kind has to break this test rather than
    /// slip through into neither the ledger nor an alert.
    #[test]
    fn every_missing_reading_is_classified_by_who_can_fix_it() {
        fn expected_rate(read: RateRead) -> Option<MissingCause> {
            match read {
                RateRead::Measured { .. } => None,
                RateRead::NoDelta(RateMiss::NoTraffic)
                | RateRead::NoBaseline(RateMiss::NoTraffic) => Some(MissingCause::NoTraffic),
                RateRead::NoDelta(RateMiss::CounterWentBackwards)
                | RateRead::NoBaseline(RateMiss::CounterWentBackwards) => {
                    Some(MissingCause::Unusable)
                }
                RateRead::SemanticsMismatch { .. } => Some(MissingCause::Unusable),
            }
        }
        fn expected_latency(read: LatencyRead) -> Option<MissingCause> {
            match read {
                LatencyRead::Measured(_) => None,
                LatencyRead::NoSeries | LatencyRead::NoObservations | LatencyRead::Restarted => {
                    Some(MissingCause::NoTraffic)
                }
                LatencyRead::Malformed => Some(MissingCause::Unusable),
            }
        }
        let rates = [
            RateRead::Measured {
                candidate: 0.0,
                baseline: 0.0,
            },
            RateRead::NoDelta(RateMiss::NoTraffic),
            RateRead::NoDelta(RateMiss::CounterWentBackwards),
            RateRead::NoBaseline(RateMiss::NoTraffic),
            RateRead::NoBaseline(RateMiss::CounterWentBackwards),
            RateRead::SemanticsMismatch {
                old: CounterSemantics::Windowed,
                new: CounterSemantics::Cumulative,
            },
        ];
        for read in rates {
            assert_eq!(read.blind().map(|(cause, _)| cause), expected_rate(read));
            // The ledger decides "was there a reading" from the label, the alert
            // decides "should this be raised" from the cause. Both must answer
            // the same way for the same variant, or the ledger reports no
            // reading while the alert surface reports nothing wrong.
            assert_eq!(read.label() == "measured", read.blind().is_none());
        }
        let latencies = [
            LatencyRead::Measured(1.0),
            LatencyRead::NoSeries,
            LatencyRead::NoObservations,
            LatencyRead::Restarted,
            LatencyRead::Malformed,
        ];
        for read in latencies {
            assert_eq!(read.missing_cause(), expected_latency(read));
            assert_eq!(read.label() == "measured", read.missing_cause().is_none());
        }
    }

    /// Two sides that disagree on semantics is a judgement surface that does not
    /// stand: every tick of the watch carries that cause, and what created it —
    /// a roll that changed the declared semantics — is the change being promoted.
    #[test]
    fn a_semantics_change_blinds_the_gate_and_names_both_sides() {
        let puller = test_puller();
        let windowed = CounterSemantics::Windowed;
        let cumulative = CounterSemantics::Cumulative;
        let w = CanaryWindow {
            old: side(windowed, signals(2.0, 100.0)),
            new: side(cumulative, signals(0.0, 0.0)),
        };
        let (baseline_history, candidate_history) = p99_points(100.0);
        let mut old = side(windowed, signals(5.0, 200.0));
        old.hist = baseline_history;
        let mut new = side(cumulative, signals(50.0, 1_200.0));
        new.hist = candidate_history;
        let (result, mut coverage) = one_tick(&puller, &w, &old, &new);
        assert!(result.is_ok(), "口径不明不能回滚：{result:?}");
        coverage.pod_checks = 20;
        // The latency gate read (histogram buckets do not depend on counter
        // semantics); the error-rate gate did not.
        let blind = coverage.blind_gates();
        assert_eq!(blind.len(), 1, "{blind:?}");
        assert_eq!(blind[0].gate, "error-rate");
        assert_eq!(blind[0].cause, MissingCause::Unusable);
        assert!(
            blind[0].why.contains("old=windowed new=cumulative"),
            "告警要说清是哪一侧从什么变成了什么: {}",
            blind[0].why
        );
        let message = blind[0].message(20);
        assert!(message.contains("error-rate"), "{message}");
        assert!(message.contains("without this gate"), "{message}");
        // The ledger has to say so too: this gate has no reading because it
        // could not stand, not because nothing happened.
        assert!(
            coverage
                .summary()
                .contains("error-rate=NO-EVIDENCE/unusable"),
            "{}",
            coverage.summary()
        );
    }

    /// No traffic is a property of the deployment, not a broken gate: the ledger
    /// still says the gate had no evidence all watch, but nothing is raised — a
    /// healthy idle deployment should not carry a permanent row.
    #[test]
    fn an_idle_deployment_is_not_a_blind_gate() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        // Same semantics on both sides, bodies readable, but fewer new requests
        // in the window than the floor.
        let w = window_of(cumulative, signals(10.0, 1_000.0), signals(10.0, 1_000.0));
        let (baseline_history, candidate_history) = p99_points(100.0);
        let mut old = side(cumulative, signals(11.0, 2_000.0));
        old.hist = baseline_history;
        let mut new = side(cumulative, signals(11.0, 1_020.0));
        new.hist = candidate_history;
        let (result, mut coverage) = one_tick(&puller, &w, &old, &new);
        assert!(result.is_ok());
        coverage.pod_checks = 20;
        assert_eq!(coverage.outcomes_of("error-rate"), vec!["no-delta x1"]);
        assert!(
            coverage.blind_gates().is_empty(),
            "{:?}",
            coverage.blind_gates()
        );
        let summary = coverage.summary();
        assert!(summary.contains("error-rate=NO-EVIDENCE["), "{summary}");
        assert!(!summary.contains("unusable"), "{summary}");
    }

    /// One reading anywhere disqualifies a gate: that tick produced a verdict,
    /// and the blind ticks after it changed nothing the promotion rested on.
    #[test]
    fn a_gate_that_read_even_once_is_not_blind() {
        let mut coverage = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        for _ in 0..19 {
            coverage.record("error-rate", "semantics-mismatch");
            coverage.record_missing(
                "error-rate",
                Some(MissingCause::Unusable),
                "two sides disagree".into(),
            );
        }
        coverage.record("error-rate", "measured");
        coverage.record_missing("error-rate", None, String::new());
        assert!(coverage.measured("error-rate"));
        assert!(
            coverage.blind_gates().is_empty(),
            "读到过就不算盲: {:?}",
            coverage.blind_gates()
        );
    }

    /// A counter running backwards contradicts the semantics the body declares
    /// and must not be filed as an idle window: one sends someone to look at the
    /// exporter, the other calls for nothing at all.
    #[test]
    fn a_counter_going_backwards_is_unusable_not_idle() {
        let puller = test_puller();
        let cumulative = CounterSemantics::Cumulative;
        // The baseline side's rate is unreadable: its cumulative error count
        // fell.
        let w = window_of(cumulative, signals(10.0, 1_000.0), signals(10.0, 1_000.0));
        let (baseline_history, candidate_history) = p99_points(100.0);
        let mut old = side(cumulative, signals(6.0, 1_100.0));
        old.hist = baseline_history;
        let mut new = side(cumulative, signals(60.0, 1_200.0));
        new.hist = candidate_history;
        let (_, coverage) = one_tick(&puller, &w, &old, &new);
        let blind = coverage.blind_gates();
        assert_eq!(blind.len(), 1, "{blind:?}");
        assert_eq!(blind[0].gate, "error-rate");
        assert_eq!(blind[0].cause, MissingCause::Unusable);
        assert!(blind[0].why.contains("baseline"), "{}", blind[0].why);
        assert!(blind[0].why.contains("decreased"), "{}", blind[0].why);
    }

    /// A watch that never formed a reference point: neither gate ran once. Per
    /// gate that is "nothing recorded", and only a verdict of its own explains
    /// that the observation surface was never up.
    #[test]
    fn a_watch_that_never_formed_a_window_is_blind_as_a_whole() {
        let coverage = GateCoverage {
            pod_checks: 20,
            no_window: true,
            ..Default::default()
        };
        let blind = coverage.blind_gates();
        assert_eq!(blind.len(), 1, "{blind:?}");
        assert_eq!(blind[0].gate, WHOLE_WATCH_GATE);
        assert_eq!(blind[0].cause, MissingCause::Unusable);
        let message = blind[0].message(20);
        assert!(message.contains("no gate ran"), "{message}");
        assert!(message.contains("no metric judgement"), "{message}");
        // No metrics endpoint is not a fault: the ledger records it, no alert
        // is raised.
        let off = GateCoverage {
            pod_checks: 20,
            metrics_off: Some("no metrics endpoint configured"),
            ..Default::default()
        };
        assert!(off.blind_gates().is_empty(), "{:?}", off.blind_gates());
    }

    /// The verdict needs a successor: a gate that could not read is raised as a
    /// persistent alert row, and the next watch that reads it resolves the row.
    /// The condition is latched in the alert surface rather than in this process
    /// — the roll a blind gate let through is what restarts this process.
    #[tokio::test]
    async fn gate_blindness_is_latched_and_resolved_through_the_alert_sink() {
        let sink = Arc::new(RecordingSink::default());
        let puller = test_puller()
            .with_alert_sink(Some(sink.clone() as Arc<dyn cog_core::PersistentAlertSink>));

        let mut blind = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        for _ in 0..20 {
            blind.record("error-rate", "semantics-mismatch");
            blind.record_missing(
                "error-rate",
                Some(MissingCause::Unusable),
                "old=windowed new=cumulative".into(),
            );
            blind.record("latency", "measured");
        }
        puller.publish_gate_blindness(&blind).await;
        let calls = sink.take();
        // Three drives: error-rate raised, the other two resolved. A readable
        // gate is driven every watch, otherwise "blind last time, fine now"
        // leaves a row nobody clears.
        assert_eq!(calls.len(), 3, "{calls:?}");
        let fired: Vec<&(bool, String, String)> =
            calls.iter().filter(|(firing, _, _)| *firing).collect();
        assert_eq!(fired.len(), 1, "{calls:?}");
        assert_eq!(fired[0].1, format!("{CANARY_GATE_BLIND_RULE}:error-rate"));
        assert!(
            fired[0].2.contains("old=windowed new=cumulative"),
            "{}",
            fired[0].2
        );
        assert!(fired[0].2.contains("without this gate"), "{}", fired[0].2);
        assert!(calls.iter().any(|(f, k, _)| !*f && k.ends_with(":latency")));

        // The next watch reads it: the same row is resolved.
        let mut readable = GateCoverage {
            pod_checks: 20,
            ..Default::default()
        };
        readable.record("error-rate", "measured");
        readable.record("latency", "measured");
        puller.publish_gate_blindness(&readable).await;
        let calls = sink.take();
        assert!(
            calls.iter().all(|(firing, _, _)| !*firing),
            "读到了就要解除: {calls:?}"
        );
    }

    /// 正文没有语义标记时按窗口求和处理：旧版正文的行为不能因为这次改造
    /// 而变成按增量解读（那会把窗口边界的抖动当成速率）。
    #[test]
    fn absent_marker_reads_the_body_as_windowed() {
        let body = "# TYPE http_requests_total counter\n\
                    http_requests_total{status=\"200\"} 40\n\
                    http_requests_total{status=\"500\"} 10\n\
                    http_request_duration_ms_bucket{le=\"88\"} 99\n\
                    http_request_duration_ms_bucket{le=\"+Inf\"} 100\n";
        let (signals, semantics, hist) = parse_prometheus_signals(body);
        assert_eq!(semantics, CounterSemantics::Windowed);
        assert_eq!(signals.requests, 50.0);
        assert_eq!(signals.errors, 10.0);
        assert_eq!(
            p99_between(&HistogramSnapshot::default(), &hist),
            LatencyRead::Measured(88.0)
        );
        // 5xx 也在分母里：排除它会系统性放大错误率。
        assert_eq!(windowed_rate(signals), Some(0.2));
    }

    /// 正文由生产侧的那份声明拼出来：两侧各写一份字面量就会各自漂移，
    /// 而漂移的表现是抓取端静默退回窗口语义，不报错。
    #[test]
    fn producer_declaration_reads_the_body_as_cumulative() {
        let body = format!(
            "{}\nhttp_requests_total{{status=\"200\"}} 40\nhttp_requests_total{{status=\"500\"}} 10\n",
            cog_core::cumulative_semantics_declaration()
        );
        let (_, semantics, _) = parse_prometheus_signals(&body);
        assert_eq!(semantics, CounterSemantics::Cumulative);
        // 增量下限用请求增量比对，不受错误数影响。
        assert_eq!(
            error_rate(
                signals(5.0, 100.0),
                signals(15.0, 300.0),
                CounterSemantics::Cumulative,
                100.0
            ),
            Ok(0.05)
        );
        // A falling counter contradicts the semantics the body declares, so no
        // rate can be formed from a negative delta. That is not the same fact
        // as an idle window: one is a broken value surface, the other is quiet.
        assert_eq!(
            error_rate(
                signals(5.0, 300.0),
                signals(6.0, 100.0),
                CounterSemantics::Cumulative,
                10.0
            ),
            Err(RateMiss::CounterWentBackwards)
        );
        // Fewer new requests than the floor: idle, not a broken surface.
        assert_eq!(
            error_rate(
                signals(5.0, 100.0),
                signals(5.5, 105.0),
                CounterSemantics::Cumulative,
                100.0
            ),
            Err(RateMiss::NoTraffic)
        );
    }
}

#[cfg(test)]
mod config_consumer_tests {
    use super::*;

    fn blob(json: &str) -> String {
        format!(
            "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cogneva-json\n  namespace: cogneva\ndata:\n  cogneva.json: |\n{}",
            json.lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        )
    }

    /// The document has to come out of the blob, not out of the YAML around it:
    /// a reader that missed the block would compare empty documents and report no
    /// change at all, which is the failure this whole path exists to prevent.
    #[test]
    fn the_document_comes_out_of_the_configmap_blob() {
        let doc = config_document(&blob(
            r#"{"observability": {"infra_watch": {"enabled": true}}}"#,
        ));
        assert_eq!(
            doc.pointer("/observability/infra_watch/enabled"),
            Some(&serde_json::Value::Bool(true))
        );
    }

    #[test]
    fn an_unreadable_blob_is_not_an_empty_document() {
        assert!(config_document("not: [a, configmap").is_null());
        assert!(
            config_document("kind: ConfigMap\ndata:\n  other.json: |\n    {}\n").is_null(),
            "a blob with no cogneva.json entry yields no document"
        );
    }

    #[test]
    fn consumers_are_found_by_the_mount_not_by_a_list() {
        let manifest = r#"
apiVersion: v1
kind: ConfigMap
metadata:
  name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: cogneva
spec:
  template:
    spec:
      volumes:
        - name: cogneva-json
          configMap:
            name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: unrelated
spec:
  template:
    spec:
      volumes:
        - name: other
          configMap:
            name: other-config
"#;
        assert_eq!(
            mounters_of_config(manifest).expect("readable"),
            vec![("deployment", "cogneva".to_string())]
        );
    }

    /// 两面的消费形态必须是同一份清单。这一面（交付端）从清单扫读这份文档的工作
    /// 负载，部署器那一面从集群读消费者；两面各自都自洽，少认一种形态时另一面的
    /// 名单里就多一个人，没有任何读数看得出来。原先这一面**只认卷里的 `configMap`**
    /// ——一个经 `envFrom` 读这份文档的工作负载，在集群那一面是消费者、在这一面
    /// 不存在，于是按内容判该滚的那一轮漏掉它。
    ///
    /// 这里钉三处：这一面在**每一种形态上单独**都要认出来（每种形态一个工作负载，
    /// 只经那一种读这份文档——同一个工作负载六种都写，少认一种也还是被卷那条认出来，
    /// 门就白钉）；发给 kubectl 的 jsonpath 的每一列**整段**等于按同一份清单算出来
    /// 的样子（多写一列或少写一列、取错数组那一层、多一层取字段都当场红）；以及整条
    /// jsonpath 的括号里没有嵌套动作——那是它的语法，不是我的偏好，加倍的大括号会让
    /// kubectl 直接拒绝整条读法，而不是只错一列。解析器那一面按 `fields[1..]` 平摊
    /// 所有列，列序对它无所谓，所以列数与列内容就是这里要钉的全部。
    #[test]
    fn the_two_config_consumer_faces_read_the_same_paths() {
        // 六个工作负载，除最后一个外各只经一种形态读这份文档；最后一个读的是
        // 另一份 ConfigMap，用来证明这一面不是"见到 Deployment 就算"。
        let manifest = r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-volume
spec:
  template:
    spec:
      volumes:
        - name: cfg
          configMap:
            name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-projection
spec:
  template:
    spec:
      volumes:
        - name: cfg
          projected:
            sources:
              - configMap:
                  name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-envfrom
spec:
  template:
    spec:
      containers:
        - name: app
          envFrom:
            - configMapRef:
                name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-env-valuefrom
spec:
  template:
    spec:
      containers:
        - name: app
          env:
            - name: KEY
              valueFrom:
                configMapKeyRef:
                  name: cogneva-json
                  key: k
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-init-envfrom
spec:
  template:
    spec:
      initContainers:
        - name: init
          envFrom:
            - configMapRef:
                name: cogneva-json
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: by-init-env-valuefrom
spec:
  template:
    spec:
      initContainers:
        - name: init
          env:
            - name: KEY
              valueFrom:
                configMapKeyRef:
                  name: cogneva-json
                  key: k
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: reads-another-configmap
spec:
  template:
    spec:
      volumes:
        - name: other
          configMap:
            name: cogneva-prompts
"#;
        assert_eq!(
            mounters_of_config(manifest).expect("readable"),
            vec![
                ("deployment", "by-volume".to_string()),
                ("deployment", "by-projection".to_string()),
                ("deployment", "by-envfrom".to_string()),
                ("deployment", "by-env-valuefrom".to_string()),
                ("deployment", "by-init-envfrom".to_string()),
                ("deployment", "by-init-env-valuefrom".to_string()),
            ],
            "六种形态（卷、projected 源、envFrom、env.valueFrom，容器与 initContainer 各\
             占一种）每一种都要单独被认出来，读别的 ConfigMap 的不算"
        );

        let template = "spec.template.spec";
        let jsonpath = crate::mainline_deployer::config_consumer_jsonpath(template);
        // 收尾那一段先摘掉，剩下的每一列才是一整列：不摘的话最后一列会把
        // `{'\n'}{end}` 一起带上，逐列整段比对就在这里假红。
        const TAIL: &str = "{'\\n'}{end}";
        let body = jsonpath
            .strip_prefix("jsonpath=")
            .and_then(|s| s.strip_suffix(TAIL))
            .expect("这条读法必须有前导 `jsonpath=` 与收尾的换行、结束");
        let mut groups = body.split("{'|'}");
        assert_eq!(
            groups.next(),
            Some("{range .items[*]}{.metadata.name}"),
            "第一列必须是工作负载名：{jsonpath}"
        );
        let groups: Vec<&str> = groups.collect();
        assert_eq!(
            groups.len(),
            crate::mainline_deployer::CONFIG_CONSUMPTION_PATHS.len(),
            "jsonpath 的列数必须等于消费形态清单的长度：{jsonpath}"
        );
        for (group, path) in groups
            .iter()
            .zip(crate::mainline_deployer::CONFIG_CONSUMPTION_PATHS)
        {
            // 这一列**整段**等于按那份清单算出来的样子：起止、分隔、取哪一层
            // 数组、打印哪个字段，一处不对就红。断"包含某个子串"只证明我写的
            // 那一段在我写的位置——上一版就是这么放过一个把整条 jsonpath 变成
            // 解析失败的加倍大括号的。
            let (array, leaf) = path.rsplit_once("[*]").expect("每条路径点名一个数组");
            let leaf = leaf.strip_prefix('.').expect("数组后面跟一个字段");
            assert_eq!(
                group,
                &format!("{{range .{template}.{array}[*]}}{{.{leaf}}}{{','}}{{end}}"),
                "路径 {path} 的那一列与清单对不上：{group}"
            );
        }
        // 括号是 jsonpath 自己的语法，一个动作里不能再套一个：`{{…}}` 在
        // kubectl 里是 `unrecognized character in action: '{'`，整条读法当场
        // 失败。这一条断的是"目标语言能不能读"，不是"我生成的是不是我想要的
        // 那个字符串"——后者在我把带转义的大括号从 `format!` 搬进拼接时同样为
        // 真，而部署器每一轮滚动都会死在上面。
        let mut depth = 0usize;
        for ch in jsonpath.chars() {
            match ch {
                '{' => {
                    depth += 1;
                    assert!(
                        depth <= 1,
                        "jsonpath 的动作里不能套动作（kubectl：unrecognized character \
                         in action: '{{'）：{jsonpath}"
                    );
                }
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        assert_eq!(depth, 0, "jsonpath 的括号没有配平：{jsonpath}");
    }

    /// The seam the roll depends on: a section the reload path re-applies must
    /// not cost a restart, and one read at startup must.
    #[test]
    fn only_startup_sections_produce_a_restart_decision() {
        let old = config_document(&blob(r#"{"tuning": {"stream_capacity": 8}}"#));
        let new = config_document(&blob(r#"{"tuning": {"stream_capacity": 16}}"#));
        assert!(
            cog_core::config_sections::sections_needing_restart_on_change(&old, &new).is_empty(),
            "a section the reload path applies needs no rollout"
        );

        let old = config_document(&blob(
            r#"{"observability": {"infra_watch": {"rules": []}}}"#,
        ));
        let new = config_document(&blob(
            r#"{"observability": {"infra_watch": {"rules": [{"name": "pod_oom_killed"}]}}}"#,
        ));
        assert_eq!(
            cog_core::config_sections::sections_needing_restart_on_change(&old, &new),
            vec!["observability".to_string()]
        );
    }

    /// The scanner against the manifests the cluster is built from, not against a
    /// fixture written to suit it: a scan that finds nothing would be read at
    /// runtime as "no workload to roll", and a rollout that never happens is
    /// indistinguishable from one that was not needed.
    #[test]
    fn the_shipped_manifests_name_their_config_consumers() {
        let root = crate::checkout::rendered_root();
        let mut found = Vec::new();
        let mut files = 0;
        for entry in
            std::fs::read_dir(root.join("k3s-single")).expect("rendered k3s-single readable")
        {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&path).expect("manifest readable");
            match mounters_of_config(&text) {
                Ok(names) => found.extend(names),
                Err(e) => panic!("{}: manifest is not readable: {e}", path.display()),
            }
        }
        assert!(files > 0, "no manifests were read at all");
        found.sort();
        assert_eq!(
            found,
            vec![
                ("deployment", "cogneva".to_string()),
                ("deployment", "cogneva-evolution".to_string()),
            ],
            "the workloads that mount the config, read from the manifests; a rename here is a \
             rename of what the config roll targets"
        );
    }

    /// The noun the patch is sent with is the kind the manifest declares, not a
    /// word chosen by the reader.
    ///
    /// A fixed noun is the same sentence to a reviewer and a different object to
    /// the cluster: a StatefulSet mounting the config would be patched as a
    /// `deployment`, which either does not exist under that name (the roll ends
    /// in an error about a resource nobody mentioned) or does, and then the roll
    /// moves a workload that never read the document while the one that did
    /// keeps serving the old values.
    #[test]
    fn a_config_consumer_is_addressed_by_the_kind_its_manifest_declares() {
        let manifest = "\
---
kind: StatefulSet
metadata:
  name: reader
spec:
  template:
    spec:
      volumes:
        - name: cfg
          configMap:
            name: cogneva-json
---
kind: DaemonSet
metadata:
  name: collector
spec:
  template:
    spec:
      volumes:
        - name: cfg
          configMap:
            name: cogneva-json
---
kind: CronJob
metadata:
  name: nightly
spec:
  jobTemplate:
    spec:
      template:
        spec:
          volumes:
            - name: cfg
              configMap:
                name: cogneva-json
";
        assert_eq!(
            mounters_of_config(manifest).unwrap(),
            vec![
                ("statefulset", "reader".to_string()),
                ("daemonset", "collector".to_string())
            ],
            "each consumer is addressed by its own kind, and a kind whose pods live per run is \
             not a restart this roll can make"
        );
    }

    /// 大 ConfigMap 的交付不能走客户端 apply。
    ///
    /// 渲染产出的 `cogneva-json` ConfigMap 装着整套告警规则与仪表盘，体积随规则
    /// 增长；客户端 apply 会把整个对象再写一遍进
    /// `kubectl.kubernetes.io/last-applied-configuration` 注解，而注解总量有 262144
    /// 字节（256 KiB）硬上限。越过之后这个文件变动的每一次交付都在建 ConfigMap 这一步
    /// 失败——规则更新静默停在旧版。服务端 apply 不写那条注解。
    #[tokio::test]
    async fn the_config_apply_goes_server_side() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("kubectl.log");
        let kubectl = crate::test_support::write_executable(
            dir.path(),
            "kubectl",
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\ncat >> '{log}'\necho ok\n",
                log = log.display()
            ),
        );
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                kubectl_bin: kubectl.to_string_lossy().into_owned(),
                namespace: "cogneva".into(),
                work_dir: dir.path().to_string_lossy().into_owned(),
                ..Default::default()
            },
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "c".into(),
        );
        puller
            .kubectl_apply_stdin("kind: ConfigMap\nmetadata:\n  name: cogneva-json\n")
            .await
            .unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains("--server-side"),
            "客户端 apply 会把这个对象整个写进 last-applied 注解，越过 256 KiB 上限后 \
             规则交付静默停摆: {calls}"
        );
    }

    /// The roll sends the noun its reading reported, read through a real
    /// checkout and a real commit.
    ///
    /// The reading half is not enough on its own: a noun chosen by the caller
    /// (the shape this used to have) leaves the reading correct and the patch
    /// aimed at an object the manifest never named.
    #[tokio::test]
    async fn the_config_roll_patches_the_kind_the_commit_declares() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("config")).unwrap();
        std::fs::create_dir_all(repo.join("prompts")).unwrap();
        std::fs::create_dir_all(repo.join("deploy/scripts")).unwrap();
        std::fs::write(repo.join("config/cogneva.json"), "{}").unwrap();
        std::fs::write(repo.join("prompts/default.yaml"), "prompt: test\n").unwrap();
        std::fs::write(
            repo.join("deploy/scripts/render-deploy.sh"),
            "#!/usr/bin/env bash\nset -euo pipefail\nout=\"\"\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --out) out=\"$2\"; shift 2 ;;\n    *) shift ;;\n  esac\ndone\nmkdir -p \"$out/k3s-single\"\ncat > \"$out/k3s-single/42-statefulset-reader.yaml\" <<'YAML'\nkind: StatefulSet\nmetadata:\n  name: reader\nspec:\n  template:\n    spec:\n      volumes:\n        - name: cfg\n          configMap:\n            name: cogneva-json\nYAML\n",
        )
        .unwrap();
        super::tests::git(&repo, &["init"]).await;
        super::tests::git(&repo, &["config", "user.email", "t@t.com"]).await;
        super::tests::git(&repo, &["config", "user.name", "T"]).await;
        super::tests::git(&repo, &["add", "."]).await;
        super::tests::git(&repo, &["commit", "-m", "manifest"]).await;

        let calls = dir.path().join("kubectl.log");
        let kubectl = crate::test_support::write_executable(
            dir.path(),
            "kubectl",
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\necho patched\n",
                log = calls.display()
            ),
        );
        let puller = GitOpsPuller::new(
            GitOpsConfig {
                kubectl_bin: kubectl.to_string_lossy().into_owned(),
                namespace: "cogneva".into(),
                work_dir: repo.to_string_lossy().into_owned(),
                manifest_image: "localhost:30500/cogneva:test".into(),
                ..Default::default()
            },
            Arc::new(cog_test_support::MemoryStateBackend::new()),
            "c".into(),
        );

        assert_eq!(
            puller.roll_config_consumers().await.unwrap(),
            vec!["reader".to_string()]
        );
        let log = std::fs::read_to_string(&calls).unwrap();
        assert!(
            log.contains("patch statefulset reader"),
            "the manifest said StatefulSet and the roll has to address that: {log}"
        );
        assert!(
            !log.contains("patch deployment"),
            "a noun the reader did not report patches an object the manifest never named: {log}"
        );
    }

    /// A manifest that cannot be read has to end the call, not be skipped.
    ///
    /// The regression does not look like a failure, it looks like a hang:
    /// `serde_yaml` hands back the same errored document without advancing the
    /// parser, so "skip it and read the next one" never returns. The assertion
    /// therefore runs on a thread with a deadline -- not returning is the
    /// failure, instead of the whole suite being held down. The leaked spinning
    /// thread is harmless: process exit takes it.
    #[test]
    fn an_unreadable_manifest_returns_instead_of_spinning() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let out = mounters_of_config("kind: Deployment\nmetadata:\n  name: cogneva\n  [torn\n");
            let _ = tx.send(match out {
                Ok(names) => format!("returned Ok({names:?})"),
                Err(e) => format!("{e}"),
            });
        });
        match rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(reading) => assert!(
                reading.contains("not readable as YAML"),
                "a torn manifest has to come back as an error, got: {reading}"
            ),
            Err(_) => panic!(
                "reading a torn manifest never returned: the document loop is \
                 spinning on an errored document"
            ),
        }
    }

    /// 用真 git 造一份带 promote tag 的 release 分支：`(bare 仓库地址, 分支名)`。
    fn promotion_repo_with_a_candidate(root: &Path) -> (String, String) {
        let bare = root.join("origin.git");
        let seed = root.join("seed");
        let branch = "evolution-release";
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        std::fs::create_dir_all(&seed).unwrap();
        git(
            root,
            &["init", "--bare", "-b", branch, bare.to_str().unwrap()],
        );
        git(&seed, &["init", "-b", branch]);
        git(&seed, &["config", "user.email", "t@example.invalid"]);
        git(&seed, &["config", "user.name", "t"]);
        std::fs::write(seed.join("README.md"), "seed\n").unwrap();
        git(&seed, &["add", "README.md"]);
        git(&seed, &["commit", "-m", "seed"]);
        git(
            &seed,
            &[
                "tag",
                "-a",
                "promote/candidate-1",
                "-m",
                "change_id=candidate-1\nlevel=l1_rollout",
            ],
        );
        git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&seed, &["push", "origin", branch, "--tags"]);
        (bare.to_string_lossy().to_string(), branch.to_string())
    }

    /// 部署正在滚另一个版本时，金丝雀不许动手。
    ///
    /// 它第一步就是改策略（maxSurge 0 / maxUnavailable 1）再换镜像：两个写者互相
    /// 顶掉的同时，换手的新旧两个 Pod 一起挂在准入账上，候选 Pod 会被额度拒掉
    /// （2026-11-01 实测：候选 Pod 被 FailedCreate 拒了 11 次，主线那一版也被换成了
    /// 候选）。这一轮应当什么都不做——尤其是**不写台账**：候选要留在 release 分支上
    /// 等下一轮，记成一次失败会让它带着一个假结局离开。
    #[tokio::test]
    async fn a_canary_does_not_start_on_top_of_a_rollout_already_underway() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo_url, branch) = promotion_repo_with_a_candidate(tmp.path());
        // 新模板还没被控制器处理（observedGeneration < generation），且新版本一个
        // 副本都没起来：这就是主线正在滚的那个现场。
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho \"2 1 1 0 0\"\n",
            tmp.path().join("kubectl.log").display()
        );
        let kubectl = crate::test_support::write_executable(tmp.path(), "fake-kubectl", &script);
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let cfg = GitOpsConfig {
            repo_url,
            branch,
            work_dir: tmp.path().join("work").to_string_lossy().to_string(),
            kubectl_bin: kubectl.to_string_lossy().to_string(),
            namespace: "cogneva".into(),
            deployment: "cogneva".into(),
            container: "cogneva".into(),
            registry: Some("localhost:30500".into()),
            // 没有这一步时这一轮会走完金丝雀；把它压到 0 让那次跑得快，
            // 本用例判的是「有没有动手」，不是看护本身。
            canary_watch_secs: 0,
            ..Default::default()
        };
        let puller = GitOpsPuller::new(cfg, ledger.clone(), "cluster-a".into());

        let handled = puller
            .poll_once()
            .await
            .expect("a deployment that is still rolling is not a poll failure");
        assert!(
            !handled,
            "nothing was promoted while the rollout is under way"
        );

        let calls = std::fs::read_to_string(tmp.path().join("kubectl.log")).unwrap();
        assert!(
            calls.contains("get deployment"),
            "the round has to ask the deployment whether it is rolling: {calls}"
        );
        assert!(
            !calls.contains("set image") && !calls.contains("patch"),
            "a canary must not write onto a deployment that is rolling another revision: {calls}"
        );
        assert!(
            ledger.recent(10).await.unwrap().is_empty(),
            "a round that stepped aside must leave the ledger untouched, so the candidate is \
             retried instead of recorded as a failure"
        );
    }

    /// 源码模式收尾孤儿 Pending 时，必须先把部署从 pause 上放下来再记 Failed。
    /// 没有这一步：paused 的部署对新模板不建 Pod，下一轮重试把镜像重新 set
    /// 一遍也滚不起来，而 Failed 不进 already_processed、Pending 已被收尾，
    /// 再没有一方会回来 resume——部署永久停在 pause（2026-11-01 实测停了 10
    /// 分钟，靠人工 kubectl rollout resume 才动）。
    #[tokio::test]
    async fn a_source_mode_retry_clears_the_pause_the_dead_canary_left_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo_url, branch) = promotion_repo_with_a_candidate(tmp.path());
        // 部署停在 pause 上：收尾时要问一次 .spec.paused，问出来是 true
        // 才有那一次 resume。
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in *spec.paused*) echo true;; esac\n",
            tmp.path().join("kubectl.log").display()
        );
        let kubectl = crate::test_support::write_executable(tmp.path(), "fake-kubectl", &script);
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        // 越过看护窗口的 Pending：死了的写者留下的尾巴。
        let stale = chrono::Utc::now() - chrono::Duration::seconds(30 * 60);
        ledger
            .record(PromotionRecord {
                id: "orphan".into(),
                change_id: "candidate-1".into(),
                level: "l1_rollout".into(),
                gate_kind: None,
                decision_reason: "test".into(),
                cluster: "cluster-a".into(),
                status: PromotionStatus::Pending,
                outcome: "pulled from release branch".into(),
                eval_summary: None,
                created_at: stale,
                updated_at: stale,
            })
            .await
            .unwrap();
        let cfg = GitOpsConfig {
            repo_url,
            branch,
            work_dir: tmp.path().join("work").to_string_lossy().to_string(),
            kubectl_bin: kubectl.to_string_lossy().to_string(),
            namespace: "cogneva".into(),
            deployment: "cogneva".into(),
            container: "cogneva".into(),
            // 源码模式：没有镜像仓库，收尾走「标 Failed 下轮重试」那条路。
            registry: None,
            ..Default::default()
        };
        let puller = GitOpsPuller::new(cfg, ledger.clone(), "cluster-a".into());

        assert!(
            puller.poll_once().await.unwrap(),
            "the orphaned Pending has to be finalized in this round"
        );

        // 一条都没问过时日志文件根本不会出现，那是"什么都没做"而不是"跑崩了"。
        let calls = std::fs::read_to_string(tmp.path().join("kubectl.log")).unwrap_or_default();
        assert!(
            calls.contains("rollout resume deployment/cogneva"),
            "a deployment left paused by a dead canary has to be resumed before the retry is \
             booked, otherwise every retry sets an image onto a paused deployment and nothing \
             rolls: {calls}"
        );
        let rec = ledger.recent(10).await.unwrap();
        let row = rec
            .iter()
            .find(|r| r.id == "orphan")
            .expect("the pending row is still there");
        assert_eq!(row.status, PromotionStatus::Failed);
    }

    /// 补收尾一条**已经换过镜像**的孤儿 Pending 时，也要先把 pause 解掉。
    ///
    /// 源码模式那条只盖住了「标 Failed 下轮重试」；镜像仓库模式这一支记的是
    /// Promoted——台账说这条候选已经落地，可 paused 的部署不为任何新模板建 Pod，
    /// 部署就停在那儿：下一次主线把 `main-<rev>` set 上来同样滚不动，而写者把它读
    /// 成「没落地」再倒回去。2026-11-01 现场就是这样顶着，候选镜像 paused、主线
    /// 每一轮都被倒回候选。判的是「记 Promoted 之前有没有那一次 resume」。
    #[tokio::test]
    async fn a_finalized_canary_does_not_leave_the_deployment_paused() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo_url, branch) = promotion_repo_with_a_candidate(tmp.path());
        // 现场是三句话：部署停在 pause、模板已经是候选镜像、Pod 其实起齐了。
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$*\" in\n\
             *spec.paused*) echo true ;;\n\
             *observedGeneration*) echo \"3 3 2 2 2\" ;;\n\
             *containers*) echo localhost:30500/cogneva:promote-candidate-1 ;;\n\
             esac\nexit 0\n",
            tmp.path().join("kubectl.log").display()
        );
        let kubectl = crate::test_support::write_executable(tmp.path(), "fake-kubectl", &script);
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let stale = chrono::Utc::now() - chrono::Duration::seconds(30 * 60);
        ledger
            .record(PromotionRecord {
                id: "orphan".into(),
                change_id: "candidate-1".into(),
                level: "l1_rollout".into(),
                gate_kind: None,
                decision_reason: "test".into(),
                cluster: "cluster-a".into(),
                status: PromotionStatus::Pending,
                outcome: "pulled from release branch".into(),
                eval_summary: None,
                created_at: stale,
                updated_at: stale,
            })
            .await
            .unwrap();
        let cfg = GitOpsConfig {
            repo_url,
            branch,
            work_dir: tmp.path().join("work").to_string_lossy().to_string(),
            kubectl_bin: kubectl.to_string_lossy().to_string(),
            namespace: "cogneva".into(),
            deployment: "cogneva".into(),
            container: "cogneva".into(),
            registry: Some("localhost:30500".into()),
            ..Default::default()
        };
        let puller = GitOpsPuller::new(cfg, ledger.clone(), "cluster-a".into());

        assert!(
            puller.poll_once().await.unwrap(),
            "the orphaned Pending has to be finalized in this round"
        );

        let calls = std::fs::read_to_string(tmp.path().join("kubectl.log")).unwrap_or_default();
        assert!(
            calls.contains("rollout resume deployment/cogneva"),
            "recording Promoted while the deployment is still paused leaves every later \
             revision unable to roll out: {calls}"
        );
        assert!(
            calls.contains(".status.observedGeneration"),
            "the pause is not the same question as the pods; the rollout still has to be \
             read after resuming: {calls}"
        );
        assert!(
            !calls.contains("rollout undo"),
            "a canary whose pods came up is not a rollback: {calls}"
        );
        let row = ledger
            .recent(10)
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.id == "orphan")
            .expect("the pending row is still there");
        assert_eq!(row.status, PromotionStatus::Promoted);
        assert!(
            row.outcome.contains("resumed the pause"),
            "the row has to say the pause was cleared by this round, not that a canary \
             completed cleanly: {}",
            row.outcome
        );
    }

    /// 一次读状态只有三种答案：完成、平台自己声明的失败、还在走。
    ///
    /// 第三种必须与第二种分开：把「还没读完」读成失败，就是 2026-10-11 那次
    /// 二十秒判词在同一张脸上的另一副样子——好的版本被 undo 掉。
    #[tokio::test]
    async fn the_rollout_read_tells_completion_failure_and_movement_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state");
        let script = format!("#!/bin/sh\ncat '{}'\n", state.display());
        let kubectl = crate::test_support::write_executable(tmp.path(), "fake-kubectl", &script);
        let cfg = GitOpsConfig {
            kubectl_bin: kubectl.to_string_lossy().to_string(),
            namespace: "cogneva".into(),
            deployment: "cogneva".into(),
            container: "cogneva".into(),
            ..Default::default()
        };
        let ledger = Arc::new(cog_test_support::MemoryStateBackend::new());
        let puller = GitOpsPuller::new(cfg, ledger, "cluster-a".into());

        std::fs::write(&state, "3 3 2 2 2\n").unwrap();
        assert!(
            matches!(puller.rollout_step().await.unwrap(), Step::Done(_)),
            "every replica ready and observed is done"
        );

        std::fs::write(&state, "3 3 2 1 1 ProgressDeadlineExceeded\n").unwrap();
        match puller.rollout_step().await.unwrap() {
            Step::Failed(why) => assert!(why.contains("ProgressDeadlineExceeded"), "{why}"),
            _ => panic!("the platform's own failure verdict was not read as one"),
        }

        std::fs::write(&state, "3 3 2 1 1\n").unwrap();
        assert!(
            matches!(puller.rollout_step().await.unwrap(), Step::Moving(_)),
            "a rollout that is still going is movement, not failure"
        );
    }
}
