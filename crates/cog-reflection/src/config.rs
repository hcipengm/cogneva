//! 晋级门 / GitOps 分发配置——cog-reflection 自有配置段。
//!
//! schema、解析、env 覆盖全部内聚在本 crate（core config.rs 不聚合单
//! crate 配置）。
//! 配置文件与主程序共用 cogneva.json 的 `self_evolution.promotion` 段，
//! env 覆盖变量保持 `COGNEVA_SELF_EVOLUTION_PROMOTION_*` /
//! `COGNEVA_GITOPS_*` 不变。

use serde::{Deserialize, Serialize};
use std::path::Path;

use cog_core::{SFError, SFResult};

use crate::registry_endpoint::{LOCAL_REGISTRY_ENV, REGISTRY_ENV};

/// 读一格旋钮：名字在一次调用里只出现一次，`get` 用它读、出错时也用它点名。
///
/// 原来每一格都写成 `if let Some(v) = get("X") { self.f = parse("X", &v)?; }`：
/// 同名字在一行里出现两遍，改一处不会报错，另一处继续按旧名字读——`get` 读不到
/// 与「没配」在调用点上同形，旋钮就静默失效。键名只交给这里，第二遍无处可写。
fn knob<T: std::str::FromStr>(
    key: &str,
    get: impl Fn(&str) -> Option<String>,
) -> SFResult<Option<T>> {
    let Some(raw) = get(key) else {
        return Ok(None);
    };
    raw.parse::<T>()
        .map(Some)
        .map_err(|_| SFError::Config(format!("{key} 值非法: {raw:?}")))
}

/// 晋级门配置：
/// change 闯过沙盒验证后，按触及文件决定晋级通道（L0 热更新 /
/// L1 金丝雀自动 / L2 人工审批 / 黑名单拒收）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PromotionGateConfig {
    /// 自动晋级总开关；false = 一键暂停自动晋级**通道**。
    ///
    /// 停的是通道选择这一轴：`AutoConfig` / `AutoRollout` 两档本来可以自动
    /// 落地，关掉之后它们与未分类一样转人工。
    ///
    /// 黑名单那一轴不在这个开关的射程里。拒收是与契约取并集的底座（见
    /// [`Self::forbidden_names`]），说的是「这条变更连沙盒都不让进」，它
    /// 不是一条通道、也没有自动/人工之分——总开关是策略，放宽不了一条底座。
    /// 判定侧的读法据此分成两处，且**两处都按这句走**：自动那一半读这个
    /// 开关（`auto_promoter` 在分级之后据此降级），拒收那一半不读它
    /// （`change_pipeline` 只看分级是不是 `Reject`）。
    ///
    /// 这句话是规格不是解释：`apply_and_test_rejects_forbidden_files_at_gate`
    /// 正是在 `enabled = false` 下要求拒收照旧生效的。
    pub enabled: bool,
    /// diff 超过该行数强制转人工审批；`None` 是不设上限。
    ///
    /// 与落地侧的行数预算同一天改成可无上限：它原先与大变更互锁——合并后的
    /// 变更超过这一格就转人工，而人工那一档没有下一个动作，等于把「能落的大变更」
    /// 实现成「排进一条永远没人走的路」。合并省下的是每一笔的固定开销，界留在这里
    /// 就把省下的又还回去了。
    pub max_diff_lines: Option<usize>,
    /// 每 24 小时自动晋级配额，超出排队。
    pub quota_per_day: u32,
    /// 连续晋级后回滚次数达到该值触发熔断（转人工模式）。
    pub rollback_breaker_threshold: u32,
    /// 连续沙盒验证失败次数达到该值触发熔断。
    pub failure_breaker_threshold: u32,
    /// 沙盒部署成功后试跑观察时长（秒），期间健康不劣化才允许晋级。
    pub soak_secs: u64,
    /// 一条等待人工审批的记录最多挂多久（秒）。到点仍未决的，按判据决断并
    /// 记因（见 `auto_promoter::sweep_expired_approvals`）。
    ///
    /// 为什么要有一个点：审批此前是终态——一条没人来批的变更既不会落地也
    /// 不会消失，只会在审批台上一直排着。等待本身不是风险控制，决断才是。
    /// 这个值是一个**覆盖位**，不是实测导出的：今天没有任何读数量过「人到
    /// 底多久会来看」，默认取一天是「人能反应过来的一个自然周期」。要改它
    /// 之前先量一次审批延迟，再把来源写在这段里。
    pub awaiting_review_timeout_secs: u64,
    /// L1 白名单路径前缀（低风险代码，可自动晋级）。
    pub whitelist_prefixes: Vec<String>,
    /// L2 核心路径前缀（必须人工审批）。判定优先于白名单。
    pub core_prefixes: Vec<String>,
    /// L0 配置路径前缀（热更新通道，不碰二进制）。
    pub config_prefixes: Vec<String>,
    /// 直接拒收的文件名（依赖清单/密钥文件），连沙盒都不让进。
    ///
    /// 只用于**往下加**：判定取契约 `PROTECTED_FILE_NAMES` 与本表的并集，
    /// 所以这里少写一个名字不会让任何文件变成可晋级（见
    /// `cog_reflection::promotion_gate::forbidden_names`）。
    pub forbidden_names: Vec<String>,
    /// 直接拒收的扩展名，同 [`Self::forbidden_names`]：与契约取并集。
    pub forbidden_extensions: Vec<String>,
    /// 直接拒收的目录分量（按路径的**每一段**比，不是按前缀），同
    /// [`Self::forbidden_names`]：与契约取并集。
    ///
    /// 判据套件（`eval`）是一条目录，而上面两份名单按最后一段比、表达不了
    /// 它——这就是这条轴单独存在的理由，不是三份并列的名单。项目自己的套件
    /// 与源码同级而不是在仓库根，所以按分量比而不是按前缀比。
    pub forbidden_dir_segments: Vec<String>,
    /// 晋级周报（eval 长期趋势）开关：周期聚合台账写报告文件 + 趋势向
    /// 下告警。
    pub trend_report_enabled: bool,
    /// 周报生成间隔（秒），默认一周。
    pub trend_report_interval_secs: u64,
    /// GitOps 分发配置。
    pub gitops: GitOpsConfig,
}

/// 每 24 小时自动晋级几条：超出的排队。
// cap: fixed — 由回退面（一天内出问题能回退到哪一版）与沙盒验证的吞吐定
// keep: 删掉后一天之内可以推进任意多版，出问题能回退到哪一版变得没有答案；由「回退面与沙盒验证吞吐」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const PROMOTION_QUOTA_PER_DAY: u32 = 3;

/// 连续晋级后回滚几次触发熔断（转人工）。
// cap: fixed — 由回滚的成因分布定：偶发一次是正常，连着两次同一类才是判据坏了
// keep: 删掉后一次偶发回滚就停掉推进，正常变更被挡在外面；由「连着两次同一类才是判据坏了」兜住
const ROLLBACK_BREAKER_THRESHOLD: u32 = 2;

/// 连续沙盒验证失败几次触发熔断。
// cap: fixed — 由沙盒环境的抖动率定：抖一次就停会把正常变更挡在外面
// keep: 删掉后沙盒抖动一次就停，正常变更被挡在外面；由「抖一次是常态、连着来才是问题」兜住
const FAILURE_BREAKER_THRESHOLD: u32 = 3;

impl Default for PromotionGateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_diff_lines: None,
            quota_per_day: PROMOTION_QUOTA_PER_DAY,
            rollback_breaker_threshold: ROLLBACK_BREAKER_THRESHOLD,
            failure_breaker_threshold: FAILURE_BREAKER_THRESHOLD,
            soak_secs: (10 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            awaiting_review_timeout_secs: cog_core::day::SECONDS_PER_DAY as u64,
            // 白名单故意收窄（宁严勿宽）：只有纯工具实现、前端、文档。
            // 未列出的路径一律按 L2 转人工。
            // `docs/` 是仓库内的外部/产品文档目录（可入库）；内部文档
            // （设计规格/审计/记录）存在仓库之外，永不入库也永不入本
            // 白名单——改内部规格的 change 走"模糊从严"
            // 自动落 L2，规格变更审批权归人。
            // `web/` 不在这张表里：WebUI 源码是一族**有自己的准入条件**的路径
            // （见 `promotion_gate::is_web_src`），按前缀塞进白名单会绕开那条条件
            // ——一笔 `web/package.json` 也在 `web/` 下，而加一个依赖不是白名单
            // 说得过去的事。
            whitelist_prefixes: vec!["crates/cog-agent/src/tools".into(), "docs/".into()],
            // `deploy/` 留在这张表里只是**混合变更的兜底**：纯粹的部署变更在分级
            // 里更早地判成自动晋级（那一族的准入条件在应用侧由程序判，判不过的变更
            // 到不了晋级门）。而一笔同时碰部署与别的族的变更，仍按核心路径转人工
            // ——它没有被哪一族的条件整笔覆盖，这里不替它猜。
            core_prefixes: vec![
                "crates/cog-core/".into(),
                "crates/cog-storage/".into(),
                "crates/cog-orchestrator/".into(),
                "crates/cog-security-gateway/".into(),
                "crates/cog-llm/".into(),
                "crates/cog-gateway/src/auth".into(),
                "crates/cog-gateway/src/security_gateway.rs".into(),
                "deploy/".into(),
            ],
            config_prefixes: vec!["prompts/".into()],
            // Derived, not transcribed: this default used to name four of the
            // contract's nine, so the promotion gate alone would have let a
            // change through that every other reader on the pipeline refuses.
            forbidden_names: cog_core::PROTECTED_FILE_NAMES
                .iter()
                .map(|n| n.to_string())
                .collect(),
            forbidden_extensions: cog_core::PROTECTED_FILE_EXTENSIONS
                .iter()
                .map(|e| e.to_string())
                .collect(),
            forbidden_dir_segments: cog_core::PROTECTED_DIR_SEGMENTS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            trend_report_enabled: true,
            trend_report_interval_secs: cog_core::day::SECONDS_PER_WEEK as u64,
            gitops: GitOpsConfig::default(),
        }
    }
}

impl PromotionGateConfig {
    /// 从 cogneva.json 的 `self_evolution.promotion` 段加载，再叠加 env
    /// 覆盖。文件或段缺失时返回 Default（enabled=false，全部变更转人工，
    /// 安全侧）；段存在但解析失败、或 env 值非法时返回 Err——配置写错
    /// 必须响亮失败，不许静默降级成默认。
    pub fn load() -> SFResult<Self> {
        let path = cog_core::paths::config_file();
        Self::load_from(Path::new(&path))
    }
    pub fn load_from(path: &Path) -> SFResult<Self> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
                match root.pointer("/self_evolution/promotion") {
                    Some(section) => serde_json::from_value(section.clone()).map_err(|e| {
                        SFError::Config(format!("{} self_evolution.promotion: {e}", path.display()))
                    })?,
                    None => Self::default(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(SFError::Config(format!("{}: {e}", path.display()))),
        };
        cfg.apply_env_with(|k| std::env::var(k).ok())?;
        Ok(cfg)
    }

    /// env 覆盖。取值经 `get` 读取（测试可注入假 env）；非法值返回 Err。
    fn apply_env_with(&mut self, get: impl Fn(&str) -> Option<String>) -> SFResult<()> {
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED", &get)? {
            self.enabled = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_MAX_DIFF_LINES", &get)? {
            self.max_diff_lines = Some(v);
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_QUOTA_PER_DAY", &get)? {
            self.quota_per_day = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_SOAK_SECS", &get)? {
            self.soak_secs = v;
        }
        if let Some(v) = knob(
            "COGNEVA_SELF_EVOLUTION_PROMOTION_AWAITING_REVIEW_TIMEOUT_SECS",
            &get,
        )? {
            self.awaiting_review_timeout_secs = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_ROLLBACK_BREAKER", &get)? {
            self.rollback_breaker_threshold = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_PROMOTION_FAILURE_BREAKER", &get)? {
            self.failure_breaker_threshold = v;
        }
        if let Some(v) = knob(
            "COGNEVA_SELF_EVOLUTION_PROMOTION_TREND_REPORT_ENABLED",
            &get,
        )? {
            self.trend_report_enabled = v;
        }
        if let Some(v) = knob(
            "COGNEVA_SELF_EVOLUTION_PROMOTION_TREND_REPORT_INTERVAL_SECS",
            &get,
        )? {
            self.trend_report_interval_secs = v;
        }
        let g = &mut self.gitops;
        if let Some(v) = knob(cog_core::env::ENV_GITOPS_ENABLED, &get)? {
            g.enabled = v;
        }
        if let Some(v) = get(cog_core::env::GITOPS_REPO_URL) {
            g.repo_url = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_BRANCH") {
            g.branch = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_POLL_INTERVAL_SECS", &get)? {
            g.poll_interval_secs = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_REGISTRY") {
            g.registry = if v.is_empty() { None } else { Some(v) };
        }
        if let Some(v) = get("COGNEVA_GITOPS_LOCAL_REGISTRY") {
            g.local_registry = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_WORK_DIR") {
            g.work_dir = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_NAMESPACE") {
            g.namespace = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_DEPLOYMENT") {
            g.deployment = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_CONTAINER") {
            g.container = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_MANIFEST_DIR") {
            g.manifest_dir = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_RENDERER_BIN") {
            g.renderer_bin = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_MANIFEST_IMAGE") {
            g.manifest_image = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_CANARY_WATCH_SECS", &get)? {
            g.canary_watch_secs = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_KUBECTL_BIN") {
            g.kubectl_bin = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_BUILDER_BIN") {
            g.builder_bin = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_CANARY_ERROR_RATE_MULTIPLIER", &get)? {
            g.canary_error_rate_multiplier = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_CANARY_P99_MULTIPLIER", &get)? {
            g.canary_p99_multiplier = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_CANARY_MIN_REQUESTS_FOR_RATE", &get)? {
            g.canary_min_requests_for_rate = v;
        }
        if let Some(v) = knob("COGNEVA_GITOPS_PULLER_ENABLED", &get)? {
            g.puller_enabled = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_GIT_USER_NAME") {
            g.git_user_name = v;
        }
        if let Some(v) = get("COGNEVA_GITOPS_GIT_USER_EMAIL") {
            g.git_user_email = v;
        }
        // 声明的两条节拍原样生效。从前读侧把它们静默抬到 15 秒与 300 秒：配置面
        // 写着 60，跑的却是 300，而没有任何一处说它被改写过。0 秒不是「越快越好」
        // 的极端，是忙等，所以拒绝而不是替换成一个没人声明的数。
        declared_cadence("gitops.poll_interval_secs", g.poll_interval_secs)?;
        declared_cadence("gitops.canary_watch_secs", g.canary_watch_secs)?;
        Ok(())
    }
}

/// 一条声明的节拍只有两种归宿：原样用，或点名拒绝。
pub(crate) fn declared_cadence(field: &str, secs: u64) -> SFResult<()> {
    if secs == 0 {
        return Err(SFError::Config(format!(
            "{field} 为 0 秒：那是忙等，不是一个节拍。给它一个周期，或关掉这条循环。"
        )));
    }
    Ok(())
}

/// 按变更一次的执行 Job：一次最多派几个、Job 自己的资源面与时限。
///
/// 默认 `enabled=false`——与从前逐字相同，执行留在常驻进程里。这不是保守取值，
/// 而是因为打开它是一次**资源预算决定**，不是一次配置翻转：Job 的容器必须声明
/// `limits.cpu`（不声明时命名空间 LimitRange 的 `defaultCpu` 会按 500m 补齐，而
/// release 构建在这一档上限下会被限流到跑不完整个构建预算），而声明出来的那一份
/// 要占命名空间 `limits.cpu` 的配额。那份配额已经按「稳态 15 + 判据 Job 2 +
/// 替换期 1.5」恰好算满，多一个消费者之前要先决定从谁身上切：进化负载自己的 4 核
/// 里切一份给 Job，还是抬命名空间上限。这个旋钮不替那个决定做选择，它只保证决定
/// 之后一个值就能生效。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangeJobConfig {
    pub enabled: bool,
    /// 一次最多同时派几个执行 Job。默认 1：与常驻进程里逐条处理的并发度相同，
    /// 也是命名空间配额在现状下容得下的数。值真的用来限并发派发——派满就等。
    pub max_parallel: usize,
    /// 派发后等这个 Job 结束的上界（秒）。它**不是** Job 的期限：Job 里没有
    /// `activeDeadlineSeconds`，死活由容器自己的存活探针按进度文件判（一步都不
    /// 推进超过窗口才判死）。这个数只是派发方的耐心——等不到就先去干别的，下一
    /// 轮再来看；Job 名是确定的，重新 apply 不会派重。默认值是算出来的：验证预算
    /// 3600 + 构建预算 3600 + 构建闸门排队 1800 + 收尾 600。改那两个预算就要一起
    /// 重算它。
    pub deadline_secs: u64,
    /// Job 结束后对象保留的时长（秒），供事后读日志与终止消息。
    pub ttl_secs_after_finished: u64,
    /// 轮询 Job 状态的间隔（秒）。
    pub poll_interval_secs: u64,
    /// Job 容器的资源面（K8s quantity 字符串）。缺任何一项都会把该容器的 QoS
    /// 打回 BestEffort，而它偏偏是决定「这条变更过不过」的那个进程。取值来自本
    /// Pod 在真实 release 构建中的实测（工作集峰值 1.41GiB、CPU 速率 1.16 核）；
    /// 内存上限给到实测峰值的数倍，因为 rustc 的峰值远高于平均值。
    pub job_cpu_request: String,
    pub job_memory_request: String,
    pub job_cpu_limit: String,
    pub job_memory_limit: String,
    /// 执行 Job 的镜像拉取策略。Job 的镜像取自本 Pod 的 `imageID`（带摘要），
    /// 同一节点上必然已在本地，故默认 `IfNotPresent`。
    pub image_pull_policy: String,
    /// 请求文件与结果文件的落点（共享卷内的目录，按变更 id 再分一层）。
    pub delivery_dir: String,
    /// 派发方调用的 kubectl。默认按 PATH 找 `kubectl`：K3s 的多调用二进制挂在
    /// `/usr/local/bin/kubectl`，它按 `argv` 的第一个参数决定自己是谁，所以这个
    /// 路径同时就是 kubectl；标准 K8s 或镜像自带 kubectl 时同样在 PATH 上。
    /// 派发方向集群要的只有这一条命令。
    pub kubectl_bin: String,
}

/// 派发方在 Job 结束之后还留给自己的收尾时间：读日志、记终止消息、清对象。
// cap: fixed — 收尾那几步是分钟级的：十分钟够它跑完，再长只是白等
// keep: 删掉后收尾几步没有上限，一轮执行可以停在删 Job 上；由「收尾是分钟级」兜住
const CHANGE_JOB_TEARDOWN_SECS: u64 = 600;

/// 同时派几个执行 Job：进程内那条路一次只跑一个构建，并发窗口只有派发这一侧
/// 才有意义，而它受命名空间配额约束。
// cap: fixed — 由命名空间 limits.cpu 的余量 ÷ 一个 Job 的请求量定
// keep: 删掉后变更 Job 可以一起起，命名空间的 cpu 余量被一次吃完；由「余量 ÷ 一个 Job 的请求量」兜住
const CHANGE_JOB_MAX_PARALLEL: usize = 1;

/// 派发后多久看一次 Job 的状态：太密只是把同一个答案取回来。
// cap: fixed — 由一次 Job 的最短执行时长定：轮询要短于它，又不能比它密一个量级
// keep: 删掉后轮询要么比一次 Job 还密，要么比它稀一个量级；由「一次 Job 的最短执行时长」兜住
const CHANGE_JOB_POLL_INTERVAL_SECS: u64 = 10;

impl Default for ChangeJobConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_parallel: CHANGE_JOB_MAX_PARALLEL,
            // 算出来的，不是挑的：验证预算 ＋ 构建预算 ＋ 构建闸门排队 ＋ 收尾。
            // 四段里改任何一段，这个上界跟着改（见字段上的注释）。
            deadline_secs: crate::promotion_eval::DEFAULT_EVAL_TIMEOUT_SECS
                + crate::build_gate::SWITCH_FIELD_WAIT.as_secs()
                + cog_core::config::BuildGateConfig::default().wait_secs
                + CHANGE_JOB_TEARDOWN_SECS,
            ttl_secs_after_finished: cog_core::day::SECONDS_PER_DAY as u64,
            poll_interval_secs: CHANGE_JOB_POLL_INTERVAL_SECS,
            job_cpu_request: "500m".into(),
            job_memory_request: "2Gi".into(),
            job_cpu_limit: "2000m".into(),
            job_memory_limit: "6Gi".into(),
            image_pull_policy: "IfNotPresent".into(),
            delivery_dir: cog_core::paths::app_path_str("sandbox/change-exec"),
            kubectl_bin: "kubectl".into(),
        }
    }
}

impl ChangeJobConfig {
    /// 从 cogneva.json 的 `self_evolution.change_job` 段加载，再叠加 env 覆盖。
    /// 文件或段缺失时返回 Default（enabled=false，等于从前）。段存在但解析失败、
    /// 或 env 值非法时返回 Err——配置写错必须响亮失败，不许静默降级成默认。
    pub fn load() -> SFResult<Self> {
        let path = cog_core::paths::config_file();
        Self::load_from(Path::new(&path))
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
                match root.pointer("/self_evolution/change_job") {
                    Some(section) => serde_json::from_value(section.clone()).map_err(|e| {
                        SFError::Config(format!(
                            "{} self_evolution.change_job: {e}",
                            path.display()
                        ))
                    })?,
                    None => Self::default(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(SFError::Config(format!("{}: {e}", path.display()))),
        };
        cfg.apply_env_with(|k| std::env::var(k).ok())?;
        if cfg.enabled {
            // 声明了要派 Job，这两个数就是这份声明的执行面：0 秒是忙等，
            // 0 个并发窗口等于一次也派不出去。读到它们的那一层从前各换成一个数，
            // 声明的值与生效的值于是有两个。
            declared_cadence(
                "self_evolution.change_job.poll_interval_secs",
                cfg.poll_interval_secs,
            )?;
            if cfg.max_parallel == 0 {
                return Err(SFError::Config(
                    "self_evolution.change_job.max_parallel 声明为 0：一次也派不出去的并发窗口不是一个窗口。至少给 1。"
                        .into(),
                ));
            }
        }
        Ok(cfg)
    }

    /// env 覆盖。取值经 `get` 读取（测试可注入假 env）；非法值返回 Err。
    pub fn apply_env_with(&mut self, get: impl Fn(&str) -> Option<String>) -> SFResult<()> {
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_ENABLED", &get)? {
            self.enabled = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MAX_PARALLEL", &get)? {
            self.max_parallel = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_DEADLINE_SECS", &get)? {
            self.deadline_secs = v;
        }
        if let Some(v) = knob("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_POLL_INTERVAL_SECS", &get)? {
            self.poll_interval_secs = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_CPU_REQUEST") {
            self.job_cpu_request = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MEMORY_REQUEST") {
            self.job_memory_request = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_CPU_LIMIT") {
            self.job_cpu_limit = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MEMORY_LIMIT") {
            self.job_memory_limit = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_DELIVERY_DIR") {
            self.delivery_dir = v;
        }
        if let Some(v) = get("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_KUBECTL_BIN") {
            self.kubectl_bin = v;
        }
        Ok(())
    }
}

/// 生成侧的行数上限，与落地侧同源。
///
/// 落地侧（`cog-github` 的 `LandingPolicy`）从 cogneva.json 的
/// `github_integration.landing_policy.max_changed_lines` 读它；这里读**同一个键**，
/// 不另起一个自进化配置段。两份数各写一个的后果实测过：生成侧放行一份 480 行的
/// 变更、落地侧按 200 行判超限，变更在流水线末尾才被拦下，前面的构建与沙盒验证
/// 全部白跑。
///
/// 生成侧越早知道上限，越能在写盘前让生成器缩小范围；把判据只写进 prompt 靠模型
/// 自觉是不够的，模型数不准行数。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GenerationLimits {
    /// `None` is "no ceiling": a deployment that wants one sets the same key
    /// the landing channel reads.
    ///
    /// 落地侧 `LandingPolicy::max_changed_lines` 的默认值。这是**默认**不是
    /// 第二份定义：配置文件里有那一节时以它为准，两边读的是同一个键。
    /// `crates/cogneva` 的测试钉住这两个默认值相等，任一侧单独改动会红。
    /// 也正是因为它现在是 `None`（派生默认就是它），这里不再手写 `Default`：
    /// 手写一个与派生一模一样的实现会被 clippy 的 `derivable_impls` 判红。
    pub max_changed_lines: Option<usize>,
}

impl GenerationLimits {
    /// 从 cogneva.json 的 `github_integration.landing_policy` 段读取，再叠加
    /// env 覆盖。文件或段缺失时返回 Default；段存在但取值不是非负整数时返回
    /// Err——配置写错必须响亮失败，不许静默降级成默认。
    pub fn load() -> SFResult<Self> {
        let path = cog_core::paths::config_file();
        Self::load_from(Path::new(&path))
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
                match root.pointer("/github_integration/landing_policy/max_changed_lines") {
                    Some(v) if v.is_null() => Self::default(),
                    Some(v) => Self {
                        max_changed_lines: Some(v.as_u64().ok_or_else(|| {
                            SFError::Config(format!(
                                "{} github_integration.landing_policy.max_changed_lines: 要非负整数或 null，读到 {v}",
                                path.display()
                            ))
                        })? as usize),
                    },
                    None => Self::default(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(SFError::Config(format!("{}: {e}", path.display()))),
        };
        cfg.apply_env_with(|k| std::env::var(k).ok())?;
        Ok(cfg)
    }

    /// env 覆盖。取值经 `get` 读取（测试可注入假 env）；非法值返回 Err。
    pub fn apply_env_with(&mut self, get: impl Fn(&str) -> Option<String>) -> SFResult<()> {
        if let Some(v) = knob("COGNEVA_GENERATION_MAX_CHANGED_LINES", &get)? {
            self.max_changed_lines = Some(v);
        }
        Ok(())
    }
}

/// 基线移植触发器配置（规则3：公版出新 release tag 后把历代晋级变更
/// 自治移植到新基线）。porter 本体在沙盒进化 Pod 内运行，轮询上游 tag，
/// 产出 `evol/<id>` 分支与 `gen-n` 代际 tag。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BaselinePortConfig {
    /// 移植触发循环总开关。默认开启：外层已由 self_evolution.enabled 与
    /// 沙盒边界双重把门，进了沙盒的实例应当自治跟上新基线。
    pub enabled: bool,
    /// 上游 release tag 轮询间隔（秒）。
    pub poll_interval_secs: u64,
    /// 同一新基线移植失败后的重试冷却（秒）；成功移植永久不再重跑。
    pub retry_cooldown_secs: u64,
}

impl Default for BaselinePortConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_secs: cog_core::day::SECONDS_PER_HOUR as u64,
            retry_cooldown_secs: cog_core::day::SECONDS_PER_DAY as u64,
        }
    }
}

impl BaselinePortConfig {
    /// 从 cogneva.json 的 `self_evolution.baseline_port` 段加载，再叠加
    /// env 覆盖。文件或段缺失时返回 Default；段存在但解析失败、或 env
    /// 值非法时返回 Err——配置写错必须响亮失败。
    pub fn load() -> SFResult<Self> {
        let path = cog_core::paths::config_file();
        Self::load_from(Path::new(&path))
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        let mut cfg = match std::fs::read_to_string(path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
                match root.pointer("/self_evolution/baseline_port") {
                    Some(section) => serde_json::from_value(section.clone()).map_err(|e| {
                        SFError::Config(format!(
                            "{} self_evolution.baseline_port: {e}",
                            path.display()
                        ))
                    })?,
                    None => Self::default(),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(SFError::Config(format!("{}: {e}", path.display()))),
        };
        cfg.apply_env_with(|k| std::env::var(k).ok())?;
        Ok(cfg)
    }

    /// env 覆盖。取值经 `get` 读取（测试可注入假 env）；非法值返回 Err。
    fn apply_env_with(&mut self, get: impl Fn(&str) -> Option<String>) -> SFResult<()> {
        if let Some(v) = knob("COGNEVA_BASELINE_PORT_ENABLED", &get)? {
            self.enabled = v;
        }
        if let Some(v) = knob("COGNEVA_BASELINE_PORT_POLL_INTERVAL_SECS", &get)? {
            self.poll_interval_secs = v;
        }
        if let Some(v) = knob("COGNEVA_BASELINE_PORT_RETRY_COOLDOWN_SECS", &get)? {
            self.retry_cooldown_secs = v;
        }
        Ok(())
    }
}

/// 金丝雀默认的看护窗口。
///
/// 它同时是「一份暂停最久能挂多久」的那一半：滚动侧等别人留下的 `paused` 时按
/// 这个数算残渣，两个数必须同源，否则那边的界会比这边的看护还短，一次正在进行的
/// 看护会被当成残渣 resume 掉。
// cap: fixed — 一次金丝雀最多看十分钟：更久只是在占用一次滚动的验证时间内不给结论
// keep: 删掉后金丝雀没有看护窗口，要么不看结论就放、要么无限看下去；由「一次滚动的验证时间」兜住
pub const DEFAULT_CANARY_WATCH_SECS: u64 = 600;

/// 看护结束到滚动收场之间留的余量：resume/undo、全量滚动都在这段里做完。
/// 与 [`DEFAULT_CANARY_WATCH_SECS`] 相加就是一份暂停的最长持有期。
// cap: fixed — 收场余量取看护窗口的一半：resume/undo 与一次全量滚动都在这段里做完
// keep: 删掉后放行时 resume/undo 与全量滚动没有做完的余量，暂停状态被下一次操作打断；由「看护窗口的一半」兜住
pub const CANARY_PAUSE_GRACE_SECS: u64 = 300;

/// GitOps 分发配置（路线 B：推送端只推中央仓库，拉取端各自自治，
/// 沙盒全程不持有任何集群凭证）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GitOpsConfig {
    pub enabled: bool,
    /// 中央仓库地址（推送端 push / 拉取端 poll，三仓库同步既有通道）。
    pub repo_url: String,
    /// 晋级 release 分支。
    pub branch: String,
    /// 拉取端轮询间隔（秒）。
    pub poll_interval_secs: u64,
    /// 外部镜像仓库（可选，跨集群生产形态）：Some 时推送端 push、拉取端 pull
    /// 该仓库；None 时走集群内 registry（NodePort localhost 引用）。
    pub registry: Option<String>,
    /// 集群内 registry 的节点侧 pull 引用（拉取端 set image 用）：
    /// kubelet/containerd 在节点上经 localhost NodePort pull，http 免 TLS。
    /// 由部署面声明（`COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY`），代码不给默认值。
    pub local_registry: String,
    /// 拉取端工作目录（checkout / 构建）。
    pub work_dir: String,
    pub kubectl_bin: String,
    /// 推送端镜像构建器可执行文件（buildah / podman）。
    pub builder_bin: String,
    pub namespace: String,
    pub deployment: String,
    pub container: String,
    /// 金丝雀单阶段看护时长（秒）。
    pub canary_watch_secs: u64,
    /// 看护阈值：错误率超过基线该倍数判定回归。
    pub canary_error_rate_multiplier: f64,
    /// 看护阈值：P99 延迟超过基线该倍数判定回归。
    pub canary_p99_multiplier: f64,
    /// 累积计数器语义下，两次抓取之间至少要新增多少个请求才允许对错误率
    /// 下结论。增量太小时一条 5xx 就能把比值抬到任意高，好版本会被判成回归；
    /// 一版错误率下限 1%，要把 1% 与 0% 分出来需要百量级的样本，故默认 100。
    pub canary_min_requests_for_rate: f64,
    /// 拉取端开关：推送端（沙盒进化 Pod）置 false，只发布晋级产物，
    /// 不在本进程跑 poll/金丝雀（沙盒无 kubectl，也不该操作生产部署）。
    pub puller_enabled: bool,
    /// 拉取端 git 身份。
    pub git_user_name: String,
    pub git_user_email: String,
    /// 现场渲染交付清单的 profile 目录名（deploy/rendered/<name>）。
    pub manifest_dir: String,
    /// 现场渲染器可执行文件；空时使用当前进程（cogneva 二进制自带 render-manifests）。
    pub renderer_bin: String,
    /// 现场渲染时写入镜像引用的读数；空时读当前部署在跑的镜像。
    pub manifest_image: String,
}

/// 金丝雀看护的判定倍数：错误率超过基线的这么多倍算回归。
// cap: fixed — 由基线的抖动幅度定：倍数小于抖动，好版本会被判成回归
// keep: 删掉这个界：由基线的抖动幅度定：倍数小于抖动，好版本会被判成回归
// not-a-bound: 由基线的抖动幅度定：倍数小于抖动，好版本会被判成回归
const CANARY_ERROR_RATE_MULTIPLIER: f64 = 1.5;

// cap: fixed — 同上，按 P99 的抖动幅度定
// keep: 删掉后金丝雀的 P99 与基线同一个数，正常抖动被读成回归；由「按 P99 的抖动幅度定」兜住
const CANARY_P99_MULTIPLIER: f64 = 1.3;

/// 累加计数器下，两次抓取之间至少要新增多少请求才允许对错误率下结论。
///
/// 这是算出来的：一版的错误率下限是 1%，要把 1% 与 0% 分开需要百量级样本，
/// 而增量太小时一条 5xx 就能把比值抬到任意高。
// cap: fixed — 由要分辨的最小错误率（1%）与置信所需的样本量定
// keep: 删掉后几条请求就算出一个错误率，一次偶发错误被读成 100%；由「要分辨 1% 所需的样本量」兜住
const CANARY_MIN_REQUESTS_FOR_RATE: f64 = 100.0;

impl Default for GitOpsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            repo_url: String::new(),
            branch: "evolution-release".into(),
            poll_interval_secs: (2 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            registry: None,
            local_registry: String::new(),
            work_dir: cog_core::paths::app_path_str("gitops"),
            kubectl_bin: "kubectl".into(),
            builder_bin: "buildah".into(),
            namespace: cog_core::topology::namespace(),
            deployment: cog_core::topology::MAIN_DEPLOYMENT.into(),
            container: cog_core::topology::MAIN_CONTAINER.into(),
            canary_watch_secs: DEFAULT_CANARY_WATCH_SECS,
            canary_error_rate_multiplier: CANARY_ERROR_RATE_MULTIPLIER,
            canary_p99_multiplier: CANARY_P99_MULTIPLIER,
            canary_min_requests_for_rate: CANARY_MIN_REQUESTS_FOR_RATE,
            puller_enabled: true,
            git_user_name: "Cogneva Self-Evolution".into(),
            git_user_email: "self-evolution@cogneva.ai".into(),
            manifest_dir: "deploy/rendered/k3s-single".into(),
            renderer_bin: String::new(),
            manifest_image: String::new(),
        }
    }
}

/// 一个滚动目标没写 `resource` 时的取值：滚动目标一开始全是 Deployment。
fn deployment_resource() -> String {
    "deployment".to_string()
}

/// 主线跟踪自动部署器的单个滚动目标。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RolloutTargetConfig {
    /// 工作负载名（`kubectl set image <resource>/<name>` 中的 name）。
    pub deployment: String,
    /// 这个目标是什么工作负载，用 kubectl 认的资源词写（`deployment` /
    /// `statefulset`）。以前这里是隐含的 `deployment`，直到沙箱执行器需要每副
    /// 副本自己的卷：卷模板只有 StatefulSet 会建，而那一个词必须跟着目标走，
    /// 不能由调用处各自拼——拼错的那一处不会报错，它只会 `NotFound`，读起来
    /// 与「集群里没有这个对象」同形。
    ///
    /// 缺省是 `deployment`：配置文件里没写这一格的旧部署照旧能滚。
    #[serde(default = "deployment_resource")]
    pub resource: String,
    /// 目标内容器名。
    pub container: String,
    /// Pod 标签 app.kubernetes.io/component（健康检查选择器用）。
    pub component: String,
    /// Pod 标签 app.kubernetes.io/name（健康检查选择器用）。主应用/网关/
    /// 执行器的 name 都是 `cogneva`，必须 name+component 双标签才能区分。
    pub name: String,
    /// 该 Deployment 在清单目录内的文件名。滚版时 Job 以 apply 这份清单
    /// （镜像改写为目标不可变 tag）交付完整 Pod spec——env/卷/挂载的变更
    /// 因此随镜像一起到达集群；None 时该目标退回 set image 旧路径。
    /// 文件名对不上时按清单自己的 `kind` + `metadata.name` 反查（预渲染目录的
    /// 文件名带渲染序号，与这里的名字不同），所以这个度声明的是"目标有没有
    /// 随镜像下发的清单"，不是"文件在产出侧叫什么"。
    #[serde(default)]
    pub manifest: Option<String>,
}

/// 上游跟踪的代码平台。取值决定网关 git 透传面的路径段（`/git/{slug}/`）；
/// 凭证由网关在出口注入，本进程不持有任何 token。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodePlatform {
    Github,
    Gitee,
}

impl CodePlatform {
    pub fn slug(self) -> &'static str {
        match self {
            CodePlatform::Github => crate::GITHUB_PLATFORM,
            CodePlatform::Gitee => crate::GITEE_PLATFORM,
        }
    }

    /// Whether this platform reports CI check runs the deployer can ask about.
    ///
    /// Gitee is a source mirror here; its API has no check-runs surface and the
    /// gateway's Gitee token is rate-limited/app-scoped. Requiring a verdict
    /// from it turns every green GitHub revision into "no CI verdict" as soon
    /// as that API answers 401/404, so the CI gate asks only platforms that
    /// actually run CI.
    pub fn has_ci_checks(self) -> bool {
        matches!(self, CodePlatform::Github)
    }
}

/// 一个被跟踪的上游：平台 + `owner/repo`。同一仓库在两端镜像时配两项，
/// 集群内按祖先关系择新；两端真分叉则不动主线并响亮告警——猜一个方向
/// 等于用一次分叉决定集群跑谁的代码。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpstreamTrackConfig {
    pub platform: CodePlatform,
    pub repo: String,
    /// 该平台的 API 基址（安全网关透传端点，凭证由网关出口注入）。空 =
    /// 读不到该平台的 CI 结论，滚动照常推进——把"读不到"当成失败会让一次
    /// 上游抖动停掉整条主线跟踪。留空时与 `repo` 同源推导。
    #[serde(default)]
    pub api_base: Option<String>,
}
/// 主线跟踪自动部署器配置：进化 Pod 内常驻循环，检测集群内 bare 仓库
/// （/host-git）公版 main 前进后，沙盒内增量构建 → buildah 叠层推集群内
/// registry → 派独立 Job 门禁滚动四个 deployment，失败自动回滚。
/// bare 的 main 由本部署器自己从各上游平台拉取推进（upstreams），
/// 不再依赖宿主机上的定时器喂仓。
/// 默认关闭：依赖 RBAC/NetworkPolicy/registry 就位，缺失时不空转报错。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MainlineDeployerConfig {
    pub enabled: bool,
    /// 轮询 bare 仓库 main 的间隔（秒）。
    pub poll_interval_secs: u64,
    /// 集群内 bare 仓库路径（git --git-dir 用）。
    pub bare_repo: String,
    /// 跟踪的上游分支。
    pub branch: String,
    /// 上游跟踪源。空 = 不跟踪上游（只跟随 bare，需外部喂仓）。留空时从
    /// `github_integration` / `gitee_integration` 的 `repo` 推导——仓库身份
    /// 只有一个家，部署器只消费它，不另写一份。
    pub upstreams: Vec<UpstreamTrackConfig>,
    /// 网关 git 透传根：上游 URL = `{base}/{platform}/{owner}/{repo}.git`，
    /// 凭证由网关在出口注入。空 = 不跟踪上游。
    pub git_proxy_base: String,
    /// buildah 在进化 Pod 内 push/from 的 registry 端点（集群 DNS，http）：
    /// Pod 内可解析 svc 名，配合 --tls-verify=false。
    ///
    /// 由部署面声明（`COGNEVA_MAINLINE_DEPLOYER_REGISTRY`），代码不给默认值：拼一个
    /// 兜底地址等于把 `clusterRegistry.port` 抄成第二份，改 values 时它留在旧端口上。
    /// 启用部署器却没声明，`apply_env_with` 直接报错。
    pub registry: String,
    /// kubelet 在节点上 pull 镜像的引用端点（NodePort localhost，http 免 TLS）：
    /// 节点 containerd 不解析集群 DNS，Job manifest 与 set image 的镜像引用
    /// 必须用这个端点；与 registry 指向同一个 registry 的两条访问路径。
    ///
    /// 与 `registry` 同一处置：由 `COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY` 声明。
    pub local_registry: String,
    pub namespace: String,
    pub builder_bin: String,
    pub kubectl_bin: String,
    /// 滚动 Job Pod 内 kubectl 的供给：宿主 k3s 多调用二进制路径
    /// （K3s 为 /usr/local/bin/k3s），非空时 Job 以 hostPath File 挂到
    /// /usr/local/bin/kubectl；空串表示镜像自带 kubectl、不挂宿主文件。
    pub kubectl_host_path: String,
    /// 状态/锁文件目录（sandbox PVC 上，跨重启持久）。
    pub state_dir: String,
    /// cargo build --jobs 值（4C/7.5G 节点禁并发构建，默认 2）。
    pub cargo_build_jobs: u32,
    /// 四部署全部滚完后的 soak 观察窗（秒）。
    pub soak_secs: u64,
    /// Pod 重启次数超过该值判病。
    pub restart_threshold: u32,
    /// **环境类**失败后的限速窗（秒）：环境类失败不含版本结论，只决定隔多久
    /// 再看一眼这台集群。版本类不走这个窗——"这个 rev 还让不让再滚"由失败
    /// 落点的证据回答，没有时间维度和次数上限。
    pub failure_cooldown_secs: u64,
    /// 单个 deployment 滚动等待超时（秒）。只计"就绪"预算：Pod 的 init
    /// 容器还在跑时不计入（见 startup_timeout_secs）。
    pub rollout_timeout_secs: u64,
    /// 单个 deployment 启动阶段的上界（秒）：Pod 的 init 容器尚未结束时
    /// 滚动处于启动阶段，此阶段不计入 rollout_timeout_secs。种子/镜像拉取
    /// 是必须在主容器之前结束的背景准备工作，其耗时与本次要上线的版本
    /// 无关；把它算进就绪预算，一次慢克隆就能把好版本拖过预算判成失败
    /// 回滚。此值是启动阶段自己的上界：init 真卡死时不能无限等，否则拿不到
    /// 干净回滚。
    pub startup_timeout_secs: u64,
    /// Resource face of the rollout Job's container (requests/limits, K8s
    /// quantity strings). Missing any of them drops that container's QoS back
    /// to BestEffort; why it must not be BestEffort is argued at the Job
    /// manifest. The default is sized from the container's own history instead
    /// of its idle state: a run averages 0.07-0.12 cores with a busiest minute
    /// of 0.37, 63-92% of CFS periods are throttled at a 500m cap, and the
    /// working-set peak reaches 243MiB. `cpu_request` is also this container's
    /// CFS weight, so a request of a few millicores -- the lowest claim in the
    /// namespace by an order of magnitude -- makes it the first to be squeezed
    /// while its preflight reads run. `cpu_limit` was one core, on the theory
    /// that a burst which is not itself parallel cannot be throttled by one;
    /// the container's own cgroup under that value read `cpu.max`
    /// 100000/100000 with 261 of 509 active periods throttled and 4.85s of CPU
    /// time clipped from a 36.3s run whose 30-second peak was 0.41 cores, so
    /// the theory was wrong and the limit is re-measured upward instead.
    /// `memory_limit` is twice the measured peak, since the GC thrashes as the
    /// heap nears the cap and this process decides whether to roll back.
    pub job_cpu_request: String,
    pub job_memory_request: String,
    pub job_cpu_limit: String,
    pub job_memory_limit: String,
    /// 空闲心跳日志的最小间隔（秒）。SameRev 收敛路径静默返回（无推进即
    /// 无日志），单凭日志无法证明部署器存活；心跳按该间隔打一条 INFO
    /// 状态摘要（bare HEAD / last_good / in_flight / 失败计数）。0 表示
    /// 每轮轮询都打。
    pub heartbeat_log_secs: u64,
    /// 清单目录（仓库内相对路径）。两种形态都消费：目录里有
    /// `kustomization.yaml` 就按它的 resources 列表读（这才是发布资源集的权威
    /// 顺序），否则按平铺的预渲染目录读（文件名前缀是渲染序号，字典序即渲染
    /// 顺序）。滚动 Job 按结果 apply 支撑资源（configmap/service/RBAC/基础设施
    /// 负载），集群级资源（Namespace/StorageClass 等）属安装期产物、自动跳过，
    /// Secret 按设计不入清单、出现即拒绝。
    pub manifest_dir: String,
    /// 是否让滚动 Job 以 apply 仓库清单交付完整 spec。false 时退回纯
    /// set image 旧路径（清单变更不随镜像下发）。
    pub deliver_manifests: bool,
    /// 可观测性栈清单的收敛面（与主线滚动的四部署是两条独立的判据）。
    pub observability_stack: ObservabilityStackConfig,
    /// 滚动目标，顺序即滚动顺序。默认：网关代理面先行，进化宿主最后。
    pub targets: Vec<RolloutTargetConfig>,
    /// registry 走查边车发布容量读数的端口（Service 的 `http` 端点）。它挂在
    /// push 端点那个 Service 上，所以这里只声明端口：主机名与要重启的
    /// Deployment 名都是同一个对象，取 `registry` 端点的主机部分（见
    /// `MainlineDeployer::registry_name`）。
    pub registry_walker_port: u16,
    /// 走查覆盖的 claim 名：容量读数按这个标签取值，与卷上的声明量同一个对象。
    ///
    /// 与卷走查共用一个声明（`COGNEVA_REGISTRY_CLAIM`，见 registry_footprint）：
    /// 同一个进程里两个消费面问的是同一张卷，两个名字只会漂移成一个问 A、一个
    /// 问 B。空 = 没有声明 = 本进程不回收这张卷。
    pub registry_claim: String,
    /// 保留多少个 `main-<rev>` 镜像 tag。回收的**释放**发生在叠层基底稳定
    /// 之后：一个 rev 一层，删掉老 tag 才会让那层失去引用（见 ensure_base_seed）。
    pub registry_retention: usize,
    /// 卷占用达到声明的这个比例就做一轮回收（0～1，比例而非绝对量：声明量
    /// 改了不用跟着改这里）。
    pub registry_maintenance_threshold: f64,
    /// 两轮回收之间的最短间隔（秒）。回收只把占用降到"还引用着的那些"，
    /// 读数若仍高于阈值，没有它就会变成每个轮询都重启一次 registry。
    pub registry_maintenance_cooldown_secs: u64,
}

/// registry 走查读取器监听的端口：node exporter 的约定口，走查按它抓同一个
/// 读数，换端口等于换一个抓取方。
// cap: fixed — node exporter 约定端口 9100
// keep: 删掉后抓取端不知道自己该连哪个口，读数在部署里对不上；由「node exporter 约定端口 9100」兜住
const REGISTRY_WALKER_PORT: u16 = 9100;

/// 构建 Job 起几个 cargo 作业：这台构建机能同时跑几个线程就几个。
///
/// 构建是 CPU 密集的，作业数超过核数只会在同一台机器上互相抢；写死成 2 是
/// 在替这台没量过的机器拍一个数。
fn default_cargo_build_jobs() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

/// 新部署起来后被重启几次算「没起来」。
// cap: fixed — 由启动期的探针节奏定：一次重启是滚动的常态，两次就是没起来
// keep: 删掉后一次正常滚动重启就被读成没起来，主线被误停；由「一次是常态、两次是没起来」兜住
const MAINLINE_RESTART_THRESHOLD: u32 = 1;

/// 注册表里留多少个 rev：这是回退面的深度，不是磁盘容量。
// cap: fixed — 由回退面要有多深定：真正的下界是 keep 集，这个数只管有多久的历史
// keep: 删掉后历史没有深度，回退面只剩 keep 集，上一版一被替换就找不回来；由「回退面要有多深」兜住
const REGISTRY_RETENTION: usize = 20;

/// 回收在占用达到声明容量的这个比例时动手：规则在 1.0 开火，回收要走在它前面。
// cap: fixed — 由告警规则的触发线定：它是那条线的一半，中间留一倍余量
// keep: 删掉后维护的触发线与告警线重合，维护在告警之前没有余量可走；由「告警触发线的一半」兜住
const REGISTRY_MAINTENANCE_THRESHOLD: f64 = 0.5;

impl Default for MainlineDeployerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            poll_interval_secs: (10 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            bare_repo: cog_core::paths::TREE_REPO.into(),
            branch: "main".into(),
            upstreams: Vec::new(),
            git_proxy_base: String::new(),
            registry: String::new(),
            local_registry: String::new(),
            namespace: cog_core::topology::namespace(),
            builder_bin: "buildah".into(),
            kubectl_bin: "kubectl".into(),
            kubectl_host_path: String::new(),
            state_dir: cog_core::paths::app_path_str("sandbox/mainline"),
            cargo_build_jobs: default_cargo_build_jobs(),
            soak_secs: (2 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            restart_threshold: MAINLINE_RESTART_THRESHOLD,
            failure_cooldown_secs: cog_core::day::SECONDS_PER_HOUR as u64,
            rollout_timeout_secs: (5 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            startup_timeout_secs: (15 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            job_cpu_request: "200m".into(),
            job_memory_request: "64Mi".into(),
            job_cpu_limit: "2".into(),
            job_memory_limit: "512Mi".into(),
            heartbeat_log_secs: cog_core::day::SECONDS_PER_HOUR as u64,
            manifest_dir: "deploy/rendered/k3s-single".into(),
            deliver_manifests: true,
            observability_stack: ObservabilityStackConfig::default(),
            registry_walker_port: REGISTRY_WALKER_PORT,
            // 由 `COGNEVA_REGISTRY_CLAIM` 填（走查边车那条声明）；没声明就是不回收。
            registry_claim: String::new(),
            // 20 个 rev ≈ 20 次滚动的回退面，按每 rev 一层的叠层增量算约
            // 0.8 GB；比值本身不构成约束（10Gi 的卷装得下），定它的是"回退
            // 面要有多深"。真正的下界是 keep 集：在飞、上一版好、当前部署、
            // 仍被 Job 钉住的 rev 一律不删，与这个数无关。
            registry_retention: REGISTRY_RETENTION,
            // 声明量的一半：规则 data_volume_over_declared_size 在 1.0 开火，
            // 回收在它之前把占用压回叠层基底的大小，中间留出一倍余量。
            registry_maintenance_threshold: REGISTRY_MAINTENANCE_THRESHOLD,
            // cap: fixed — 维护环两趟之间的冷却：六小时是「一天最多四趟」的编制，不是按量伸缩的界
            // keep: 删掉后维护环一天可以跑任意多趟，把 API 与日志刷满；由「一天最多四趟」兜住
            registry_maintenance_cooldown_secs: 6 * cog_core::day::SECONDS_PER_HOUR as u64,
            targets: vec![
                RolloutTargetConfig {
                    deployment: cog_core::topology::SECURITY_GATEWAY.into(),
                    resource: deployment_resource(),
                    container: "security-gateway".into(),
                    component: cog_core::topology::COMPONENT_SECURITY_GATEWAY.into(),
                    name: cog_core::topology::WORKLOAD_NAME.into(),
                    manifest: Some("gateway-deployment.yaml".into()),
                },
                // 执行器是 StatefulSet：每副副本一块自己的卷，而卷模板只有
                // StatefulSet 会建。它仍然是一个滚动目标——发布面按目标下发的
                // 那份清单里就是 StatefulSet，`set image` 的回落路径也认这个词。
                RolloutTargetConfig {
                    deployment: cog_core::topology::SANDBOX_EXECUTOR.into(),
                    resource: "statefulset".into(),
                    container: "sandbox-executor".into(),
                    component: cog_core::topology::COMPONENT_SANDBOX_EXECUTOR.into(),
                    name: cog_core::topology::WORKLOAD_NAME.into(),
                    manifest: Some("sandbox-executor-statefulset.yaml".into()),
                },
                RolloutTargetConfig {
                    deployment: cog_core::topology::MAIN_DEPLOYMENT.into(),
                    resource: deployment_resource(),
                    container: cog_core::topology::MAIN_CONTAINER.into(),
                    component: cog_core::topology::COMPONENT_GATEWAY.into(),
                    name: cog_core::topology::WORKLOAD_NAME.into(),
                    manifest: Some("deployment.yaml".into()),
                },
                RolloutTargetConfig {
                    deployment: cog_core::topology::EVOLUTION.into(),
                    resource: deployment_resource(),
                    container: cog_core::topology::MAIN_CONTAINER.into(),
                    component: cog_core::topology::COMPONENT_EVOLUTION.into(),
                    name: cog_core::topology::EVOLUTION.into(),
                    manifest: Some("evolution-deployment.yaml".into()),
                },
            ],
        }
    }
}

/// 可观测性栈清单的收敛配置。
///
/// 这个栈的清单（`deploy/observability/manifests/**`）只有安装脚本一条交付
/// 路径，装完一次之后仓库与现场各走各的：改探针预算、改资源、改面板都只是改
/// git，集群要等下一次有人想起来跑安装脚本。于是这里给它们一个周期收敛面——
/// 按仓库当前 rev 的内容 apply，把现场修回声明态，并把修不回的部分报出去。
///
/// 三件它**不做**的事，都是刻意的：装 helm chart（要网络与 helm，属安装期）、
/// 应用 `Role`/`RoleBinding`（一份清单能长出权限就等于权限可以自我扩张）、
/// 创建 Namespace（集群级，属安装期）。这三样缺失时它报出来，不自己补。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ObservabilityStackConfig {
    /// 默认开：这条路的缺陷正是"没人跑"，默认关等于把缺陷留在原地。
    /// 没有这个栈的部署（比如不带监控的 k8s-standard）在这里显式关掉。
    pub enabled: bool,
    /// 两轮收敛之间的间隔（秒）。下限见 [`Self::MIN_INTERVAL_SECS`]。
    pub interval_secs: u64,
    /// 清单目录（仓库内相对路径，与安装脚本的 `manifests/` 同一处）。
    pub manifest_dir: String,
    /// 清单所在命名空间。apply 落在这里，也是"栈没装"的判据来源（不存在的
    /// 命名空间会让 apply 报错，据此报出"整机不存在"）。
    pub namespace: String,
    /// 日志/时序明细后端（Loki / ClickHouse）是否交付。与安装脚本的
    /// `BACKENDS` 是同一个开关的两面：清单的处置表把这两个文件标成
    /// `backends`，两边都读它。
    pub backends: bool,
}

impl ObservabilityStackConfig {
    /// 间隔下限：低于它，一次 apply 还没落地就进下一轮，日志与 API 都被刷屏。
    // cap: fixed — 间隔下限：低于它，一次 apply 还没落地就进下一轮，日志与 API 都被刷屏
    // keep: 删掉后一轮 apply 还没落地就进下一轮，日志与 API 被刷屏；由「间隔下限」兜住
    pub const MIN_INTERVAL_SECS: u64 = 60;
}

impl Default for ObservabilityStackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_secs: (5 * cog_core::day::SECONDS_PER_MINUTE) as u64,
            manifest_dir: "deploy/observability/manifests".into(),
            namespace: "monitoring".into(),
            backends: true,
        }
    }
}

/// 跟踪源留空时，从 `github_integration` / `gitee_integration` 的 `repo`
/// 推导：同一仓库在两端镜像，两端都跟。两个平台都关或都没有 repo 时返回
/// 空列表——那表示"这台部署不跟踪上游"，不是错误，但部署器会据此在心跳里
/// 明说（只跟随 bare 的部署必须能从日志看出来，否则它和"跟踪坏了"长得一样）。
fn upstreams_from_integrations(
    root: &serde_json::Value,
    get: impl Fn(&str) -> Option<String>,
) -> Vec<UpstreamTrackConfig> {
    let mut out = Vec::new();
    for (platform, pointer, api_env) in [
        (
            CodePlatform::Github,
            "/github_integration",
            cog_core::contract::ci::GITHUB_API_BASE_ENV,
        ),
        (
            CodePlatform::Gitee,
            "/gitee_integration",
            cog_core::contract::ci::GITEE_API_BASE_ENV,
        ),
    ] {
        let Some(section) = root.pointer(pointer) else {
            continue;
        };
        if section.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let repo = section
            .get("repo")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if repo.is_empty() {
            continue;
        }
        // 基址与 repo 的来源顺序一致：先是集成段自己的字段，再是该平台的
        // env 覆盖（部署里真正设的就是 env，段字段多为 null）。
        let api_base = section
            .get("api_base")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| get(api_env).map(|v| v.trim().to_string()))
            .filter(|s| !s.is_empty());
        out.push(UpstreamTrackConfig {
            platform,
            repo: repo.to_string(),
            api_base,
        });
    }
    out
}

impl MainlineDeployerConfig {
    /// 从 cogneva.json 的 `self_evolution.mainline_deployer` 段加载，再叠加
    /// env 覆盖。文件或段缺失时返回 Default（enabled=false，安全侧）；
    /// 段存在但解析失败、或 env 值非法时返回 Err——配置写错必须响亮失败。
    pub fn load() -> SFResult<Self> {
        let path = cog_core::paths::config_file();
        Self::load_from(Path::new(&path))
    }

    pub fn load_from(path: &Path) -> SFResult<Self> {
        let (mut cfg, root) = match std::fs::read_to_string(path) {
            Ok(text) => {
                let root: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| SFError::Config(format!("{}: {e}", path.display())))?;
                let cfg = match root.pointer("/self_evolution/mainline_deployer") {
                    Some(section) => serde_json::from_value(section.clone()).map_err(|e| {
                        SFError::Config(format!(
                            "{} self_evolution.mainline_deployer: {e}",
                            path.display()
                        ))
                    })?,
                    None => Self::default(),
                };
                (cfg, Some(root))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Self::default(), None),
            Err(e) => return Err(SFError::Config(format!("{}: {e}", path.display()))),
        };
        cfg.apply_env_with(|k| std::env::var(k).ok())?;
        if cfg.upstreams.is_empty() {
            if let Some(root) = root.as_ref() {
                cfg.upstreams = upstreams_from_integrations(root, |k| std::env::var(k).ok());
            }
        }
        Ok(cfg)
    }

    /// env 覆盖。取值经 `get` 读取（测试可注入假 env）；非法值返回 Err。
    pub fn apply_env_with(&mut self, get: impl Fn(&str) -> Option<String>) -> SFResult<()> {
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_ENABLED", &get)? {
            self.enabled = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_POLL_INTERVAL_SECS", &get)? {
            self.poll_interval_secs = v;
        }
        declared_cadence(
            "self_evolution.mainline_deployer.poll_interval_secs",
            self.poll_interval_secs,
        )?;
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_BARE_REPO") {
            self.bare_repo = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_BRANCH") {
            self.branch = v;
        }
        if let Some(v) = get(cog_core::env::GIT_PROXY_BASE) {
            self.git_proxy_base = v;
        }
        if let Some(v) = get(REGISTRY_ENV) {
            self.registry = v;
        }
        if let Some(v) = get(LOCAL_REGISTRY_ENV) {
            self.local_registry = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_NAMESPACE") {
            self.namespace = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_STATE_DIR") {
            self.state_dir = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_CARGO_BUILD_JOBS", &get)? {
            self.cargo_build_jobs = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_SOAK_SECS", &get)? {
            self.soak_secs = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_RESTART_THRESHOLD", &get)? {
            self.restart_threshold = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_FAILURE_COOLDOWN_SECS", &get)? {
            self.failure_cooldown_secs = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_TIMEOUT_SECS", &get)? {
            self.rollout_timeout_secs = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_STARTUP_TIMEOUT_SECS", &get)? {
            self.startup_timeout_secs = v;
        }
        if let Some(v) = get(cog_core::env::ROLLOUT_JOB_CPU_REQUEST) {
            self.job_cpu_request = v;
        }
        if let Some(v) = get(cog_core::env::ROLLOUT_JOB_MEMORY_REQUEST) {
            self.job_memory_request = v;
        }
        if let Some(v) = get(cog_core::env::ROLLOUT_JOB_CPU_LIMIT) {
            self.job_cpu_limit = v;
        }
        if let Some(v) = get(cog_core::env::ROLLOUT_JOB_MEMORY_LIMIT) {
            self.job_memory_limit = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_HEARTBEAT_LOG_SECS", &get)? {
            self.heartbeat_log_secs = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_MANIFEST_DIR") {
            self.manifest_dir = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_DELIVER_MANIFESTS", &get)? {
            self.deliver_manifests = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_STACK_ENABLED", &get)? {
            self.observability_stack.enabled = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_STACK_INTERVAL_SECS", &get)? {
            self.observability_stack.interval_secs = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_STACK_MANIFEST_DIR") {
            self.observability_stack.manifest_dir = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_STACK_NAMESPACE") {
            self.observability_stack.namespace = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_STACK_BACKENDS", &get)? {
            self.observability_stack.backends = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_BUILDER_BIN") {
            self.builder_bin = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_KUBECTL_BIN") {
            self.kubectl_bin = v;
        }
        if let Some(v) = get("COGNEVA_MAINLINE_DEPLOYER_KUBECTL_HOST_PATH") {
            self.kubectl_host_path = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_REGISTRY_WALKER_PORT", &get)? {
            self.registry_walker_port = v;
        }
        // 卷族的声明，不是本节的声明：走查边车照着它量，回收照着它判，两个
        // 消费面在同一份 env 上取同一个名字。
        if let Some(v) = get(crate::registry_footprint::CLAIM_ENV) {
            self.registry_claim = v;
        }
        if let Some(v) = knob("COGNEVA_MAINLINE_DEPLOYER_REGISTRY_RETENTION", &get)? {
            self.registry_retention = v;
        }
        if let Some(v) = knob(
            "COGNEVA_MAINLINE_DEPLOYER_REGISTRY_MAINTENANCE_THRESHOLD",
            &get,
        )? {
            self.registry_maintenance_threshold = v;
        }
        if let Some(v) = knob(
            "COGNEVA_MAINLINE_DEPLOYER_REGISTRY_MAINTENANCE_COOLDOWN_SECS",
            &get,
        )? {
            self.registry_maintenance_cooldown_secs = v;
        }
        // 启用部署器就必须知道往哪推、节点从哪拉。两条端点都是部署面的事实
        // （chart 从 clusterRegistry.port / nodePort 渲染），代码里没有默认值可退：
        // 缺一条时拒绝启动，比推到 `/{repo}:{tag}` 这种不合法引用上、或推到猜出来
        // 的旧端口上，都要早一步说清楚。
        if self.enabled {
            for (key, value) in [
                (REGISTRY_ENV, &self.registry),
                (LOCAL_REGISTRY_ENV, &self.local_registry),
            ] {
                if value.trim().is_empty() {
                    return Err(SFError::Config(format!(
                        "{key} 没声明：部署器已启用，registry 端点由部署面给出，\
                         代码不拼集群内地址"
                    )));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn baseline_port_defaults_and_section_load() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-bp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        // 段缺失：默认开启，默认节奏。
        std::fs::write(&path, r#"{"self_evolution": {"enabled": true}}"#).unwrap();
        let cfg = BaselinePortConfig::load_from(&path).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.poll_interval_secs, 3600);
        assert_eq!(cfg.retry_cooldown_secs, 86_400);
        // 段存在：按段取值，未写字段保持默认。
        std::fs::write(
            &path,
            r#"{"self_evolution": {"baseline_port": {"enabled": false, "poll_interval_secs": 120}}}"#,
        )
        .unwrap();
        let cfg = BaselinePortConfig::load_from(&path).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.poll_interval_secs, 120);
        assert_eq!(cfg.retry_cooldown_secs, 86_400);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn baseline_port_env_overrides_and_invalid_is_loud() {
        let env: HashMap<&str, &str> = [
            ("COGNEVA_BASELINE_PORT_ENABLED", "false"),
            ("COGNEVA_BASELINE_PORT_RETRY_COOLDOWN_SECS", "3600"),
        ]
        .into_iter()
        .collect();
        let mut cfg = BaselinePortConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.retry_cooldown_secs, 3600);

        let bad: HashMap<&str, &str> = [("COGNEVA_BASELINE_PORT_ENABLED", "maybe")]
            .into_iter()
            .collect();
        let mut cfg = BaselinePortConfig::default();
        assert!(cfg
            .apply_env_with(|k| bad.get(k).map(|s| s.to_string()))
            .is_err());
    }

    /// 栈收敛的每个度都要能从部署面改：段不在 cogneva.json 里（这个部署
    /// 全走 env 层），少一个 env 键就等于那个度钉死在代码里。
    #[test]
    fn stack_env_overrides_and_invalid_is_loud() {
        let env: HashMap<&str, &str> = [
            ("COGNEVA_MAINLINE_DEPLOYER_STACK_ENABLED", "false"),
            ("COGNEVA_MAINLINE_DEPLOYER_STACK_INTERVAL_SECS", "900"),
            (
                "COGNEVA_MAINLINE_DEPLOYER_STACK_MANIFEST_DIR",
                "deploy/other",
            ),
            ("COGNEVA_MAINLINE_DEPLOYER_STACK_NAMESPACE", "mon"),
            ("COGNEVA_MAINLINE_DEPLOYER_STACK_BACKENDS", "false"),
        ]
        .into_iter()
        .collect();
        let mut cfg = MainlineDeployerConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        let stack = &cfg.observability_stack;
        assert!(!stack.enabled);
        assert_eq!(stack.interval_secs, 900);
        assert_eq!(stack.manifest_dir, "deploy/other");
        assert_eq!(stack.namespace, "mon");
        assert!(!stack.backends);

        let bad: HashMap<&str, &str> = [("COGNEVA_MAINLINE_DEPLOYER_STACK_INTERVAL_SECS", "soon")]
            .into_iter()
            .collect();
        let mut cfg = MainlineDeployerConfig::default();
        assert!(cfg
            .apply_env_with(|k| bad.get(k).map(|s| s.to_string()))
            .is_err());
    }

    /// 仓库身份只有一个家：部署器的上游跟踪源留空时从既有的集成段推导，
    /// 两端镜像都跟——只跟一端会让另一个平台上的提交永远进不了集群。
    #[test]
    fn mainline_upstreams_default_to_both_integration_repos() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-ml-up-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{
              "self_evolution": {"enabled": true},
              "github_integration": {"enabled": true, "repo": "o/r"},
              "gitee_integration": {"enabled": true, "repo": "o/r"}
            }"#,
        )
        .unwrap();
        let cfg = MainlineDeployerConfig::load_from(&path).unwrap();
        let platforms: Vec<&str> = cfg.upstreams.iter().map(|u| u.platform.slug()).collect();
        assert_eq!(platforms, vec!["github", "gitee"]);
        assert!(cfg.upstreams.iter().all(|u| u.repo == "o/r"));

        // 显式写了跟踪源就以显式为准，不再推导。
        std::fs::write(
            &path,
            r#"{
              "self_evolution": {"mainline_deployer": {"upstreams": [{"platform": "gitee", "repo": "x/y"}]}},
              "github_integration": {"enabled": true, "repo": "o/r"},
              "gitee_integration": {"enabled": true, "repo": "o/r"}
            }"#,
        )
        .unwrap();
        let cfg = MainlineDeployerConfig::load_from(&path).unwrap();
        assert_eq!(cfg.upstreams.len(), 1);
        assert_eq!(cfg.upstreams[0].repo, "x/y");
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 关掉或没配 repo 的平台不进跟踪列表：那表示这台部署不跟这一端，
    /// 不是"跟一个空仓库"。
    #[test]
    fn disabled_platforms_are_not_tracked() {
        let root: serde_json::Value = serde_json::from_str(
            r#"{
              "github_integration": {"enabled": false, "repo": "o/r"},
              "gitee_integration": {"enabled": true, "repo": "  "}
            }"#,
        )
        .unwrap();
        assert!(upstreams_from_integrations(&root, |_| None).is_empty());
    }

    /// 滚动门禁要读该 rev 的 CI 结论，所以跟踪项必须带上读得到的基址；
    /// 段字段优先，其次该平台自己的 env 覆盖（部署里设的正是 env）。
    #[test]
    fn only_platforms_with_ci_are_asked_for_a_ci_verdict() {
        assert!(CodePlatform::Github.has_ci_checks());
        assert!(!CodePlatform::Gitee.has_ci_checks());
    }

    #[test]
    fn upstreams_carry_the_platform_api_base() {
        let root: serde_json::Value = serde_json::from_str(
            r#"{
              "github_integration": {"enabled": true, "repo": "o/r",
                                     "api_base": "http://gw:8081/github"},
              "gitee_integration": {"enabled": true, "repo": "o/r", "api_base": null}
            }"#,
        )
        .unwrap();
        let ups = upstreams_from_integrations(&root, |k| {
            (k == "COGNEVA_GITEE_API_BASE").then(|| "http://gw:8081/gitee".to_string())
        });
        assert_eq!(ups[0].api_base.as_deref(), Some("http://gw:8081/github"));
        assert_eq!(ups[1].api_base.as_deref(), Some("http://gw:8081/gitee"));

        // 两处都没有基址：跟踪照常，只是读不到 CI 结论（门禁按无证据放行）。
        let bare: serde_json::Value =
            serde_json::from_str(r#"{"github_integration": {"enabled": true, "repo": "o/r"}}"#)
                .unwrap();
        let ups = upstreams_from_integrations(&bare, |_| None);
        assert!(ups[0].api_base.is_none());
        assert_eq!(ups[0].repo, "o/r");
    }

    #[test]
    fn default_is_safe_side() {
        let cfg = PromotionGateConfig::default();
        assert!(!cfg.enabled);
        assert!(!cfg.gitops.enabled);
        assert!(cfg.gitops.puller_enabled);
    }

    #[test]
    fn load_missing_file_returns_default() {
        let cfg = PromotionGateConfig::load_from(Path::new("/nonexistent/cogneva.json")).unwrap();
        assert!(!cfg.enabled);
    }

    #[test]
    fn load_reads_promotion_section() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"self_evolution": {"enabled": true, "promotion": {
                "enabled": true, "quota_per_day": 7,
                "gitops": {"enabled": true, "repo_url": "/host-git", "poll_interval_secs": 30}
            }}}"#,
        )
        .unwrap();
        let cfg = PromotionGateConfig::load_from(&path).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.quota_per_day, 7);
        assert!(cfg.gitops.enabled);
        assert_eq!(cfg.gitops.repo_url, "/host-git");
        assert_eq!(cfg.gitops.poll_interval_secs, 30);
        // 段内未写的字段保持默认
        assert_eq!(cfg.gitops.branch, "evolution-release");
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn load_section_missing_returns_default() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-cfg2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(&path, r#"{"self_evolution": {"enabled": true}}"#).unwrap();
        let cfg = PromotionGateConfig::load_from(&path).unwrap();
        assert!(!cfg.enabled);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn load_malformed_section_is_loud_error() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-cfg3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"self_evolution": {"promotion": {"quota_per_day": "not-a-number"}}}"#,
        )
        .unwrap();
        assert!(PromotionGateConfig::load_from(&path).is_err());
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn env_overrides_section() {
        let env: HashMap<&str, &str> = [
            (cog_core::env::ENV_GITOPS_ENABLED, "true"),
            ("COGNEVA_GITOPS_REPO_URL", "/host-git"),
            ("COGNEVA_GITOPS_POLL_INTERVAL_SECS", "30"),
            ("COGNEVA_GITOPS_CANARY_WATCH_SECS", "60"),
            ("COGNEVA_GITOPS_REGISTRY", "localhost"),
            ("COGNEVA_GITOPS_PULLER_ENABLED", "false"),
            ("COGNEVA_GITOPS_CANARY_P99_MULTIPLIER", "1.9"),
            ("COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED", "true"),
            ("COGNEVA_SELF_EVOLUTION_PROMOTION_QUOTA_PER_DAY", "5"),
        ]
        .into_iter()
        .collect();
        let mut cfg = PromotionGateConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.quota_per_day, 5);
        assert!(cfg.gitops.enabled);
        assert_eq!(cfg.gitops.repo_url, "/host-git");
        assert_eq!(cfg.gitops.poll_interval_secs, 30);
        assert_eq!(cfg.gitops.canary_watch_secs, 60);
        assert_eq!(cfg.gitops.registry.as_deref(), Some("localhost"));
        assert!(!cfg.gitops.puller_enabled);
        assert!((cfg.gitops.canary_p99_multiplier - 1.9).abs() < f64::EPSILON);
    }

    /// 声明的节拍只有两种归宿：原样用，或点名拒绝 0。
    #[test]
    fn only_zero_is_refused_as_a_cadence() {
        assert!(declared_cadence("x", 1).is_ok());
        let refused = declared_cadence("x", 0).expect_err("0 秒是忙等");
        assert!(refused.to_string().contains('x'), "{refused}");
    }

    /// 声明的 10 秒 / 45 秒原样落到配置上（从前读侧换成 15 秒与 300 秒），
    /// 0 秒被点名拒绝。
    #[test]
    fn a_declared_gitops_cadence_survives_and_zero_is_refused() {
        let env: HashMap<&str, &str> = [
            ("COGNEVA_GITOPS_POLL_INTERVAL_SECS", "10"),
            ("COGNEVA_GITOPS_CANARY_WATCH_SECS", "45"),
        ]
        .into_iter()
        .collect();
        let mut cfg = PromotionGateConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert_eq!(cfg.gitops.poll_interval_secs, 10);
        assert_eq!(cfg.gitops.canary_watch_secs, 45);

        for (key, field) in [
            (
                "COGNEVA_GITOPS_POLL_INTERVAL_SECS",
                "gitops.poll_interval_secs",
            ),
            (
                "COGNEVA_GITOPS_CANARY_WATCH_SECS",
                "gitops.canary_watch_secs",
            ),
        ] {
            let env: HashMap<&str, &str> = [(key, "0")].into_iter().collect();
            let mut cfg = PromotionGateConfig::default();
            let refused = cfg
                .apply_env_with(|k| env.get(k).map(|s| s.to_string()))
                .unwrap_err();
            assert!(
                refused.to_string().contains(field),
                "{key}=0 说「忙等」时必须点名 {field}：{refused}"
            );
        }
    }

    /// 主线上部署器的节拍同样原样生效；0 被点名拒绝。
    #[test]
    fn a_declared_deployer_cadence_survives_and_zero_is_refused() {
        let env: HashMap<&str, &str> = [("COGNEVA_MAINLINE_DEPLOYER_POLL_INTERVAL_SECS", "12")]
            .into_iter()
            .collect();
        let mut cfg = MainlineDeployerConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert_eq!(cfg.poll_interval_secs, 12);

        let env: HashMap<&str, &str> = [("COGNEVA_MAINLINE_DEPLOYER_POLL_INTERVAL_SECS", "0")]
            .into_iter()
            .collect();
        let mut cfg = MainlineDeployerConfig::default();
        let refused = cfg
            .apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("mainline_deployer.poll_interval_secs"),
            "{refused}"
        );
    }

    #[test]
    fn env_empty_registry_means_none() {
        let env: HashMap<&str, &str> = [("COGNEVA_GITOPS_REGISTRY", "")].into_iter().collect();
        let mut cfg = PromotionGateConfig::default();
        cfg.gitops.registry = Some("old".into());
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert_eq!(cfg.gitops.registry, None);
    }

    #[test]
    fn env_invalid_value_is_loud_error() {
        let env: HashMap<&str, &str> = [(cog_core::env::ENV_GITOPS_ENABLED, "yes-please")]
            .into_iter()
            .collect();
        let mut cfg = PromotionGateConfig::default();
        assert!(cfg
            .apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .is_err());
    }

    #[test]
    fn mainline_defaults_safe_side_and_target_order() {
        let cfg = MainlineDeployerConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.targets.len(), 4);
        // 滚动顺序：网关代理面先行，进化宿主最后。
        assert_eq!(cfg.targets[0].component, "security-gateway");
        assert_eq!(cfg.targets[1].component, "sandbox-executor");
        assert_eq!(cfg.targets[2].component, "gateway");
        assert_eq!(cfg.targets[3].component, "evolution");
        // 主/网关/执行器 name 都是 cogneva，单标签选择器会跨部署误判。
        assert_eq!(cfg.targets[0].name, "cogneva");
        assert_eq!(cfg.targets[3].name, "cogneva-evolution");
    }

    #[test]
    fn change_job_section_loads_and_env_overrides() {
        let dir =
            std::env::temp_dir().join(format!("cog-reflection-cj-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"self_evolution": {"change_job": {"enabled": true, "max_parallel": 3}}}"#,
        )
        .unwrap();
        let cfg = ChangeJobConfig::load_from(&path).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.max_parallel, 3);
        // 段里没写的项取默认值，不取零。
        assert_eq!(cfg.deadline_secs, ChangeJobConfig::default().deadline_secs);
        assert_eq!(
            cfg.poll_interval_secs,
            ChangeJobConfig::default().poll_interval_secs
        );

        // 段缺席时是默认，且默认是关：等于从前，执行留在常驻进程里。
        std::fs::write(&path, r#"{"self_evolution": {"enabled": true}}"#).unwrap();
        let cfg = ChangeJobConfig::load_from(&path).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.max_parallel, 1);
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));

        let env: HashMap<&str, &str> = [
            ("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_ENABLED", "true"),
            ("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MAX_PARALLEL", "2"),
            ("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MEMORY_LIMIT", "3Gi"),
            (
                "COGNEVA_SELF_EVOLUTION_CHANGE_JOB_KUBECTL_BIN",
                "/usr/local/bin/kubectl",
            ),
        ]
        .into_iter()
        .collect();
        let mut cfg = ChangeJobConfig::default();
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.max_parallel, 2);
        assert_eq!(cfg.job_memory_limit, "3Gi");
        assert_eq!(cfg.kubectl_bin, "/usr/local/bin/kubectl");
        // 默认走 PATH 上的 kubectl：本 Pod 把 k3s 多调用二进制挂成
        // /usr/local/bin/kubectl（argv[0]=kubectl 即 kubectl），正好在 PATH 上。
        assert_eq!(ChangeJobConfig::default().kubectl_bin, "kubectl");
    }

    /// 声明要派 Job 时，节拍与并发窗口原样生效；0 秒与 0 个窗口被点名拒绝，
    /// 而不是在读它们的那一层被换成 1。
    #[test]
    fn a_declared_change_job_cadence_and_window_survive_and_zero_is_refused() {
        let dir =
            std::env::temp_dir().join(format!("cog-reflection-cj-zero-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");

        std::fs::write(
            &path,
            r#"{"self_evolution": {"change_job": {"enabled": true, "max_parallel": 2, "poll_interval_secs": 7}}}"#,
        )
        .unwrap();
        let declared = ChangeJobConfig::load_from(&path).unwrap();
        assert_eq!(declared.max_parallel, 2);
        assert_eq!(declared.poll_interval_secs, 7);

        std::fs::write(
            &path,
            r#"{"self_evolution": {"change_job": {"enabled": true, "poll_interval_secs": 0}}}"#,
        )
        .unwrap();
        let refused = ChangeJobConfig::load_from(&path).unwrap_err().to_string();
        assert!(
            refused.contains("change_job.poll_interval_secs"),
            "{refused}"
        );

        std::fs::write(
            &path,
            r#"{"self_evolution": {"change_job": {"enabled": true, "max_parallel": 0}}}"#,
        )
        .unwrap();
        let refused = ChangeJobConfig::load_from(&path).unwrap_err().to_string();
        assert!(refused.contains("max_parallel"), "{refused}");

        // 关着的时候那两个数不执行任何东西，也就没有可拒的声明。
        std::fs::write(
            &path,
            r#"{"self_evolution": {"change_job": {"enabled": false, "max_parallel": 0, "poll_interval_secs": 0}}}"#,
        )
        .unwrap();
        assert!(ChangeJobConfig::load_from(&path).is_ok());
        std::fs::remove_dir_all(&dir).ok();

        let bad: HashMap<&str, &str> = [("COGNEVA_SELF_EVOLUTION_CHANGE_JOB_MAX_PARALLEL", "nope")]
            .into_iter()
            .collect();
        assert!(ChangeJobConfig::default()
            .apply_env_with(|k| bad.get(k).map(|s| s.to_string()))
            .is_err());
    }

    #[test]
    fn mainline_section_load_and_env_overrides() {
        let dir =
            std::env::temp_dir().join(format!("cog-reflection-ml-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"self_evolution": {"mainline_deployer": {
                "enabled": true, "poll_interval_secs": 42,
                "registry": "reg.local:5000", "local_registry": "localhost:30500",
                "targets": [{"deployment": "d1", "container": "c1", "component": "gateway", "name": "cogneva"}]
            }}}"#,
        )
        .unwrap();
        let cfg = MainlineDeployerConfig::load_from(&path).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.poll_interval_secs, 42);
        assert_eq!(cfg.targets.len(), 1);
        assert_eq!(cfg.targets[0].deployment, "d1");
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));

        let env: HashMap<&str, &str> = [
            ("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "true"),
            ("COGNEVA_MAINLINE_DEPLOYER_POLL_INTERVAL_SECS", "30"),
            ("COGNEVA_MAINLINE_DEPLOYER_REGISTRY", "reg.local:5000"),
            (
                "COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY",
                "localhost:30500",
            ),
            ("COGNEVA_MAINLINE_DEPLOYER_CARGO_BUILD_JOBS", "1"),
            ("COGNEVA_MAINLINE_DEPLOYER_HEARTBEAT_LOG_SECS", "120"),
        ]
        .into_iter()
        .collect();
        let mut cfg = MainlineDeployerConfig::default();
        assert_eq!(cfg.heartbeat_log_secs, 3600);
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.poll_interval_secs, 30);
        assert_eq!(cfg.registry, "reg.local:5000");
        assert_eq!(cfg.cargo_build_jobs, 1);
        assert_eq!(cfg.heartbeat_log_secs, 120);

        let bad: HashMap<&str, &str> = [("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "nope")]
            .into_iter()
            .collect();
        let mut cfg = MainlineDeployerConfig::default();
        assert!(cfg
            .apply_env_with(|k| bad.get(k).map(|s| s.to_string()))
            .is_err());
    }

    #[test]
    fn an_enabled_deployer_without_a_declared_registry_refuses_to_start() {
        let env: HashMap<&str, &str> = [
            ("COGNEVA_MAINLINE_DEPLOYER_ENABLED", "true"),
            ("COGNEVA_MAINLINE_DEPLOYER_REGISTRY", "reg.local:5000"),
        ]
        .into_iter()
        .collect();
        let mut cfg = MainlineDeployerConfig::default();
        let err = cfg
            .apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("COGNEVA_MAINLINE_DEPLOYER_LOCAL_REGISTRY"),
            "缺的那条要点名，否则部署器跑起来才在拉镜像时现形：{err}"
        );

        // 停用的部署器不需要端点：没声明不等于错，只等于这条路径不跑。
        let mut cfg = MainlineDeployerConfig::default();
        cfg.apply_env_with(|_| None).unwrap();
        assert!(cfg.registry.is_empty());
    }

    #[test]
    fn rollout_budget_and_job_resources_come_from_the_config_surface() {
        let env: HashMap<&str, &str> = [
            ("COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_TIMEOUT_SECS", "420"),
            (cog_core::env::ROLLOUT_JOB_CPU_REQUEST, "20m"),
            (cog_core::env::ROLLOUT_JOB_MEMORY_REQUEST, "64Mi"),
            (cog_core::env::ROLLOUT_JOB_CPU_LIMIT, "1"),
            (cog_core::env::ROLLOUT_JOB_MEMORY_LIMIT, "512Mi"),
        ]
        .into_iter()
        .collect();
        let mut cfg = MainlineDeployerConfig::default();
        // 默认值不与配置面脱钩：就绪预算仍是 300s，Job 有显式 requests/limits
        // （缺任何一项都会退化成 BestEffort）。
        assert_eq!(cfg.rollout_timeout_secs, 300);
        assert!(!cfg.job_cpu_request.is_empty());
        assert!(!cfg.job_memory_request.is_empty());
        assert!(!cfg.job_cpu_limit.is_empty());
        assert!(!cfg.job_memory_limit.is_empty());
        cfg.apply_env_with(|k| env.get(k).map(|s| s.to_string()))
            .unwrap();
        assert_eq!(cfg.rollout_timeout_secs, 420);
        assert_eq!(cfg.job_cpu_request, "20m");
        assert_eq!(cfg.job_memory_request, "64Mi");
        assert_eq!(cfg.job_cpu_limit, "1");
        assert_eq!(cfg.job_memory_limit, "512Mi");
    }

    #[test]
    fn generation_limits_read_the_key_the_landing_side_reads() {
        let dir = std::env::temp_dir().join(format!("cog-reflection-gl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cogneva.json");
        // 键在：取同一个数，不另起一个自进化配置段。
        std::fs::write(
            &path,
            r#"{"github_integration": {"landing_policy": {"max_changed_lines": 137}}}"#,
        )
        .unwrap();
        assert_eq!(
            GenerationLimits::load_from(&path)
                .unwrap()
                .max_changed_lines,
            Some(137)
        );
        // 段缺失：落到落地侧的默认值。
        std::fs::write(&path, r#"{"self_evolution": {"enabled": true}}"#).unwrap();
        assert_eq!(
            GenerationLimits::load_from(&path)
                .unwrap()
                .max_changed_lines,
            None
        );
        // 类型不对：响亮失败，不静默取默认。
        std::fs::write(
            &path,
            r#"{"github_integration": {"landing_policy": {"max_changed_lines": "many"}}}"#,
        )
        .unwrap();
        assert!(GenerationLimits::load_from(&path).is_err());
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn generation_limits_env_override_and_bad_value_is_loud() {
        let mut cfg = GenerationLimits::default();
        cfg.apply_env_with(|k| {
            (k == "COGNEVA_GENERATION_MAX_CHANGED_LINES").then(|| "80".to_string())
        })
        .unwrap();
        assert_eq!(cfg.max_changed_lines, Some(80));

        let mut cfg = GenerationLimits::default();
        assert!(cfg
            .apply_env_with(|k| {
                (k == "COGNEVA_GENERATION_MAX_CHANGED_LINES").then(|| "eighty".to_string())
            })
            .is_err());
    }

    /// 晋级、派发、金丝雀与主部署的十一条默认值都读具名常量。
    #[test]
    fn the_promotion_and_deployer_defaults_read_their_names() {
        let gate = PromotionGateConfig::default();
        assert_eq!(gate.quota_per_day, PROMOTION_QUOTA_PER_DAY);
        assert_eq!(gate.rollback_breaker_threshold, ROLLBACK_BREAKER_THRESHOLD);
        assert_eq!(gate.failure_breaker_threshold, FAILURE_BREAKER_THRESHOLD);
        assert_eq!(
            gate.gitops.canary_error_rate_multiplier,
            CANARY_ERROR_RATE_MULTIPLIER
        );
        assert_eq!(gate.gitops.canary_p99_multiplier, CANARY_P99_MULTIPLIER);
        assert_eq!(
            gate.gitops.canary_min_requests_for_rate,
            CANARY_MIN_REQUESTS_FOR_RATE
        );

        let job = ChangeJobConfig::default();
        assert_eq!(job.max_parallel, CHANGE_JOB_MAX_PARALLEL);
        assert_eq!(job.poll_interval_secs, CHANGE_JOB_POLL_INTERVAL_SECS);

        let deployer = MainlineDeployerConfig::default();
        assert_eq!(deployer.restart_threshold, MAINLINE_RESTART_THRESHOLD);
        assert_eq!(deployer.registry_retention, REGISTRY_RETENTION);
        assert_eq!(
            deployer.registry_maintenance_threshold,
            REGISTRY_MAINTENANCE_THRESHOLD
        );

        let source = include_str!("config.rs");
        let names = [
            "quota_per_day",
            "rollback_breaker_threshold",
            "failure_breaker_threshold",
            "max_parallel",
            "poll_interval_secs",
            "canary_error_rate_multiplier",
            "canary_p99_multiplier",
            "canary_min_requests_for_rate",
            "restart_threshold",
            "registry_retention",
            "registry_maintenance_threshold",
        ];
        let bare: Vec<&str> = source
            .lines()
            .map(str::trim)
            .filter(|line| {
                names.iter().any(|name| {
                    line.strip_prefix(name)
                        .and_then(|rest| rest.strip_prefix(':'))
                        .map(|value| value.trim_start().starts_with(|c: char| c.is_ascii_digit()))
                        .unwrap_or(false)
                })
            })
            .collect();
        assert!(bare.is_empty(), "这些默认值要读常量：{bare:?}");
    }
}
