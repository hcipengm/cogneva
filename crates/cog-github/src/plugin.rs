//! GitHub plugin for the Cogneva plugin registry.
//!
//! When `github_integration.enabled` is set in the central config the plugin
//! builds a [`CodePlatformProvider`], publishes it as a service, and starts
//! the autonomous [`GitHubDiscoveryLoop`](crate::GitHubDiscoveryLoop)
//! (scan → triage → clarify → submit → record outcomes). Tokens are
//! resolved in this process only and never enter the sandbox.
// file-axis: one-axis — 触发: `start`：轮询、暂存排空与落地监视都由这一次插件启动一起拉起

use std::sync::{Arc, Mutex};

use tracing::{info, warn};

use crate::provider::CodePlatformProvider;

/// 暂存变更的排空循环周期：300s。
///
/// 排空要看的是外部平台侧「合并了没有」，这个数决定「合并到看见它走完」的最长
/// 滞后；一拍的代价是几次查询，密到分钟级没有收益。
// cap: fixed — 排空要等的是外部平台侧「合并了没有」，这个数就是「合并到看见它走完」的最长滞后；一拍的代价只是几次查询
// keep: 删掉后「合并到看见它走完」的滞后无界，一排空拖很久；由「这个数就是最长滞后」兜住
const STAGED_CHANGE_DRAIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

/// Background loop state, held behind a mutex because [`SystemPlugin::start`]
/// takes `&self`.
struct LoopState {
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

/// GitHub integration plugin.
pub struct GitHubPlugin {
    config: Option<crate::config::GitHubIntegrationConfig>,
    provider: Option<Arc<dyn CodePlatformProvider>>,
    /// 落地通道：init 建好、start 用它拉起 CI 监视循环。
    channel: Option<Arc<crate::landing::MainChannel>>,
    /// Gitee 侧：循环配置（策略继承 github_integration）+ 平台 provider。
    gitee: Option<(
        crate::config::GitHubIntegrationConfig,
        Arc<dyn CodePlatformProvider>,
    )>,
    /// 本插件起的后台循环的停止信号（见 `new` 处的说明）。
    shutdown: cog_core::contract::shutdown::ShutdownSignal,
    loop_state: Mutex<Option<LoopState>>,
}

type SharedLoop = Arc<tokio::sync::Mutex<crate::discovery_loop::GitHubDiscoveryLoop>>;

/// 循环名：由本插件启动的四个后台循环各一个。两个平台轮询是同一段代码的两个
/// 实例，名字必须分开——共用一个名字会让死掉的那个躲在活着的那个的心跳后面。
/// 取值集由此处的常量决定，不由流量决定。
pub const GITHUB_DISCOVERY_POLL_LOOP: &str = "github_discovery_poll";
/// 循环名，见 [`GITHUB_DISCOVERY_POLL_LOOP`] 的说明。
pub const GITEE_DISCOVERY_POLL_LOOP: &str = "gitee_discovery_poll";
/// 循环名，见 [`GITHUB_DISCOVERY_POLL_LOOP`] 的说明。
pub const STAGED_CHANGE_DRAIN_LOOP: &str = "github_staged_change_drain";
/// 循环名，见 [`GITHUB_DISCOVERY_POLL_LOOP`] 的说明。
pub const LANDING_CI_WATCH_LOOP: &str = "github_landing_ci_watch";

/// 一条部署声明的节拍要么原样生效，要么被点名拒绝；不替换成另一个数。
///
/// 零秒不是「越快越好」的极端，是忙等：循环会在上一轮刚结束时就起下一轮。
fn declared_cadence(name: &str, secs: u64) -> cog_core::SFResult<u64> {
    if secs == 0 {
        return Err(cog_core::SFError::Validation(format!(
            "{name} 声明为 0 秒：读侧会把这条循环变成忙等。给它一个周期，或关掉这条循环。"
        )));
    }
    Ok(secs)
}

/// 一条部署声明的条数要么原样生效，要么被点名拒绝；不替换成另一个数。
///
/// 零次不是「最快」的极端，是这件事从不发生：读到它的那一层从前把它换成一次，
/// 于是声明的值与生效的值有两个。
fn declared_at_least_once(name: &str, count: u32) -> cog_core::SFResult<u32> {
    if count == 0 {
        return Err(cog_core::SFError::Validation(format!(
            "{name} 声明为 0 次：这件事至少要发生一次，0 次等于它从不发生。"
        )));
    }
    Ok(count)
}

/// 平台轮询任务：间隔触发 run_once，shutdown 信号退出。
///
/// `role` 是共用库上那行租约的仲裁者（没有共用库时为 None）。发现循环的属主
/// 由此选举，不由部署标志钉死：参与发现的副本各自周期性问一次租约，只有拿着
/// 的那份真扫并产生对外副作用，属主被杀后另一个在租约到期后接管。事件入口不在
/// 租约里——网关把 issue/评论事件送到哪个进程是投递层的路由决定。
fn spawn_polling_loop(
    platform: &'static str,
    shared: SharedLoop,
    interval_secs: u64,
    role: Option<Arc<dyn cog_core::OwnerLeaseBroker>>,
    shutdown: cog_core::contract::shutdown::ShutdownSignal,
) -> tokio::task::JoinHandle<()> {
    let interval = std::time::Duration::from_secs(interval_secs);
    let name = if platform == crate::GITEE_PLATFORM {
        GITEE_DISCOVERY_POLL_LOOP
    } else {
        GITHUB_DISCOVERY_POLL_LOOP
    };
    let stop = shutdown.clone();
    cog_core::loop_health::spawn(
        name,
        cog_core::loop_health::Cadence::Periodic(interval),
        shutdown,
        // One set of handles per attempt: the body is rebuilt every time it is
        // restarted, so what it consumes has to be cloned inside the closure —
        // otherwise the second call has nothing to build itself from.
        move |beat| {
            let stop = stop.clone();
            let shared = Arc::clone(&shared);
            let role = role.clone();
            async move {
                // 租约按契约自己的节拍续：轮询间隔由配置决定，可以长过一个任期，
                // 而任期在工作期间到期会把角色交给第二个副本去扫同一批 issue。
                let role = cog_core::RoleHold::start(
                    role,
                    crate::discovery_loop::DISCOVERY_ROLE,
                    beat.clone(),
                    &stop,
                );
                loop {
                    // 每轮盖一次，抓到没有都盖：这一轮的轮询没发现新东西是常态，
                    // 不能读成循环停了。
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = stop.wait() => {
                            info!(platform, "discovery polling loop shutting down");
                            return;
                        }
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = tokio::time::sleep(interval) => {}
                    }
                    // 每次动手前现问一次，不读续租任务的上一答：丢了角色的进程要在
                    // 丢的那一轮就停手，晚了就是重复的追问。
                    if !role.may_act().await {
                        tracing::debug!(
                            platform,
                            "discovery round skipped: another process holds the role"
                        );
                        continue;
                    }
                    if let Err(e) = shared.lock().await.run_once().await {
                        warn!(platform, error = %e, "discovery round failed");
                    }
                }
            }
        },
    )
}

/// 后台周期补发暂存变更。初始化时的 drain 只覆盖"启动时通道已就绪"；向导在
/// 进程运行期间补配 token 时只有网关滚动重启、本进程不重启，暂存变更会靠这个
/// 周期任务在下一轮自动提交。补发幂等：成功的变更由 drain 删除暂存文件，
/// 失败留到下一轮。
fn spawn_staged_drain(
    channel: Arc<crate::landing::MainChannel>,
    controller: Arc<crate::contribution::ContributionController>,
    shutdown: cog_core::contract::shutdown::ShutdownSignal,
) -> tokio::task::JoinHandle<()> {
    let stop = shutdown.clone();
    cog_core::loop_health::spawn(
        STAGED_CHANGE_DRAIN_LOOP,
        cog_core::loop_health::Cadence::Periodic(STAGED_CHANGE_DRAIN_INTERVAL),
        shutdown,
        // The body is rebuilt per attempt, so handles are cloned in the closure;
        // see spawn_polling_loop.
        move |beat| {
            let stop = stop.clone();
            let channel = Arc::clone(&channel);
            let controller = Arc::clone(&controller);
            async move {
                let mut interval = tokio::time::interval(STAGED_CHANGE_DRAIN_INTERVAL);
                interval.tick().await; // 消费立即触发的首拍，让启动 drain 先跑
                loop {
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = stop.wait() => return,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = interval.tick() => {}
                    }
                    // 策略门禁：ask 档等属主逐条确认（走 ContributionControl::flush_pending），
                    // local 档永不自动回流；两者都跳过自动补发。
                    if controller.should_stage() {
                        continue;
                    }
                    if crate::pending_changes::load_pending().await.is_empty() {
                        continue;
                    }
                    let n = crate::pending_changes::drain_into(channel.as_ref()).await;
                    if n > 0 {
                        info!(count = n, "staged changes flushed by background drain");
                    }
                }
            }
        },
    )
}

/// 落地提交的 CI 监视循环：绿了收尾，红了撤销 + 重驱一次 + 记 reflection。
///
/// 循环读的是落盘记录而不是进程内状态：自进化主线在装上新二进制后会替换自身
/// 进程，落盘之前的推送与之后的监视必然分属两个进程，只有落盘的状态能跨过去。
fn spawn_landing_watch(
    channel: Arc<crate::landing::MainChannel>,
    reflection: Option<Arc<dyn cog_core::ReflectionEngine>>,
    orchestrator: Option<Arc<dyn cog_core::OrchestratorControl>>,
    interval_secs: u64,
    shutdown: cog_core::contract::shutdown::ShutdownSignal,
) -> tokio::task::JoinHandle<()> {
    let interval = std::time::Duration::from_secs(interval_secs);
    let stop = shutdown.clone();
    cog_core::loop_health::spawn(
        LANDING_CI_WATCH_LOOP,
        cog_core::loop_health::Cadence::Periodic(interval),
        shutdown,
        // The body is rebuilt per attempt, so handles are cloned in the closure;
        // see spawn_polling_loop.
        move |beat| {
            let stop = stop.clone();
            let channel = Arc::clone(&channel);
            let reflection = reflection.clone();
            let orchestrator = orchestrator.clone();
            async move {
                let mut ticker = tokio::time::interval(interval);
                loop {
                    beat.beat();
                    tokio::select! {
                        biased;
                        _ = stop.wait() => {
                            info!("landing CI watch shutting down");
                            return;
                        }
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {}
                    }
                    crate::landing::watch_landed(
                        channel.as_ref(),
                        reflection.as_deref(),
                        orchestrator.as_deref(),
                    )
                    .await;
                    // The census rides this tick because the funnel only moves when a
                    // landing or a verdict does, and this is the one loop that runs
                    // whether or not change generation is producing anything.
                    channel.publish_funnel().await;
                }
            }
        },
    )
}

impl GitHubPlugin {
    /// Create a new GitHub plugin instance.
    pub fn new() -> Self {
        Self {
            config: None,
            provider: None,
            channel: None,
            gitee: None,
            // Lives on the instance rather than in the loop state because one of
            // the loops is spawned during `init`, before there is any state to
            // store. The loops select on it and their death readings compare
            // against it: a loop that ended because this plugin is going down is
            // not a defect, and without the signal every clean shutdown would
            // read as one death per loop.
            shutdown: cog_core::contract::shutdown::ShutdownSignal::new(),
            loop_state: Mutex::new(None),
        }
    }

    /// 登记已起的后台任务，shutdown 时统一停。句柄为空就不登记：留下一个没有
    /// 任何任务的 LoopState，只会让 shutdown 多做一次空转。
    fn store_loops(
        &self,
        shutdown_tx: tokio::sync::watch::Sender<bool>,
        handles: Vec<tokio::task::JoinHandle<()>>,
    ) {
        if handles.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.loop_state.lock() {
            *guard = Some(LoopState {
                shutdown_tx,
                handles,
            });
        }
    }
}

impl Default for GitHubPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for GitHubPlugin {
    fn name(&self) -> &'static str {
        "github"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        // 贡献策略控制器：网关 admin API 经它读写属主档位、列暂存、按确认补发；
        // 无论通道是否已连接都发布，UI 才能在任何状态下读档/列暂存。
        let controller = crate::contribution::ContributionController::new_shared();
        ctx.publish_service::<dyn cog_core::ContributionControl>(controller.clone());

        // github/gitee_integration 是 cog-github 自有配置段，自读 cogneva.json。
        let mut config = crate::config::GitHubIntegrationConfig::load()?;
        let gitee_config = crate::config::GiteeIntegrationConfig::load()?;

        // 声明的节拍原样生效。从前各处把它静默抬到至少 30 秒，于是部署声明的
        // 10 秒拿到的是另一条节拍，而配置面没有任何一处说它被改写过。这里只拦
        // 「0 秒」——那不是「越快越好」的极端，是忙等——并且拒绝而不是替换成
        // 一个没人声明的数。
        if config.enabled {
            declared_cadence(
                "github_integration.poll_interval_secs",
                config.poll_interval_secs,
            )?;
            declared_cadence(
                "github_integration.landing_policy.ci_poll_interval_secs",
                config.landing_policy.ci_poll_interval_secs,
            )?;
            declared_at_least_once(
                "github_integration.landing_policy.max_land_attempts",
                config.landing_policy.max_land_attempts,
            )?;
        }
        if gitee_config.enabled {
            declared_cadence(
                "gitee_integration.poll_interval_secs",
                gitee_config.poll_interval_secs,
            )?;
        }

        // Outbound HTTP comes from the assembly's client: the timeouts, pool and
        // proxy that turn an upstream which stops answering into a failure
        // rather than a hang are defined once, and this plugin consumes the
        // contract instead of naming the crate that builds it. `requires: ["net"]`
        // on the descriptor is what makes it published by the time this runs.
        let http = ctx.require_service::<dyn cog_core::HttpClient>()?;

        // 实例自治身份（Alice#a3f9d2c1 式）：首次进化时按机器指纹自动生成，
        // 后续提交作者 / evol 分支 / PR 元数据统一引用；纯确定性，可重入。
        let identity = crate::identity::resolve(&mut config.bot_identity).await;
        info!(
            handle = %identity.handle,
            branch = %identity.branch_id,
            "instance identity resolved"
        );

        if !config.enabled && !gitee_config.enabled {
            info!("GitHubPlugin disabled (github/gitee integration both disabled)");
            return Ok(());
        }

        if config.enabled {
            let mut channel_published = false;
            match crate::default_provider(&config, http.clone()) {
                Ok(provider) => {
                    let provider: Arc<dyn CodePlatformProvider> = Arc::from(provider);
                    ctx.publish_service::<dyn CodePlatformProvider>(provider.clone());
                    info!(repo = %config.repo, "GitHubPlugin initialized");

                    // 变更落地通道：把沙盒验完的变更直接提交到主分支，并在之后
                    // 盯这次提交的 CI。工作目录未配置时从数据目录派生，通道默认
                    // 就是通的；真正的开关是贡献策略（auto/ask/local），不是路径
                    // 是否填了值。
                    // 落地账的事件写口：接上之后每一次落盘同时落一条事实，文件退成缓存。
                    // storage 插件与这一层并发 init，读不到时就只写文件（并在日志里说清）。
                    match ctx.consume_service::<dyn cog_core::EventStore>() {
                        Some(events) => crate::landing::attach_events(events),
                        None => {
                            info!("no event store in this process: landing records stay files only")
                        }
                    }
                    // 读口与写口成对：只有两边都在，盘上那份文件才退成可以被丢掉的
                    // 缓存。缺一半时落地账继续读文件（进程照常工作，只是还没切）。
                    match ctx.consume_service::<dyn cog_core::LandingFactReader>() {
                        Some(facts) => crate::landing::attach_facts(facts),
                        None => info!(
                            "no landing fact reader in this process: the landing channel keeps \
                             reading its file cache"
                        ),
                    }
                    let token = config
                        .primary_account()
                        .ok()
                        .and_then(|a| a.resolve_token().ok());
                    // 同一个仓库在两端都配了就走双推：变更落一次，两端都要收到。
                    // 只配了 GitHub 时镜像集为空，通道行为与从前完全一致。
                    let mirrors = crate::landing::mirror_targets(&config, &gitee_config);
                    if let Some(mirror) = mirrors.first() {
                        info!(mirror = %mirror.remote, repo = %mirror.repo, "landings will be pushed to a second host");
                    }
                    match crate::landing::ensure_workdir(&config, token.as_deref(), &mirrors).await
                    {
                        Ok(workdir) => {
                            let channel = Arc::new(
                                crate::landing::MainChannel::new(
                                    workdir.clone(),
                                    config.clone(),
                                    provider.clone(),
                                    controller.clone(),
                                )
                                .with_mirrors(mirrors)
                                .with_token(token.clone()),
                            );
                            // 属主在 UI 点"提交"时经 ContributionControl::flush_pending
                            // 调用同一通道，跳过策略门禁（点击即批准）。
                            controller.set_sink(channel.clone());
                            // The channel is live: take over changes staged
                            // before it was connected (best effort; failures
                            // stay staged for the next attempt). ask/local 档
                            // 不自动回流：ask 等属主逐条确认，local 永不提交上游。
                            if !controller.should_stage() {
                                let flushed =
                                    crate::pending_changes::drain_into(channel.as_ref()).await;
                                if flushed > 0 {
                                    info!(count = flushed, "took over staged changes");
                                }
                            }
                            ctx.publish_service::<dyn cog_core::ChangeSink>(channel.clone());
                            ctx.publish_service::<dyn cog_core::ChangeLanding>(channel.clone());
                            self.channel = Some(channel.clone());
                            channel_published = true;
                            info!(workdir = %workdir.display(), "GitHub landing channel published");
                        }
                        Err(e) => {
                            warn!(error = %e, "GitHub landing workdir unavailable; channel not published");
                        }
                    }

                    // 向导在进程运行期间补配 token（写入网关 Secret 后滚动重启
                    // 网关，本进程并不重启）时，上面的启动 drain 不会重跑；
                    // 后台周期补发让暂存变更在通道接通后的下一个周期被接管。
                    if let Some(channel) = self.channel.clone() {
                        spawn_staged_drain(channel, controller.clone(), self.shutdown.clone());
                    }

                    self.provider = Some(provider);
                    self.config = Some(config.clone());
                }
                Err(e) => {
                    // A missing token must not take the whole system down; the
                    // integration simply stays inactive.
                    warn!(error = %e, "GitHubPlugin provider unavailable; integration inactive");
                }
            }
            // No landing path yet (channel unconfigured, no workdir, or no
            // provider): stage generated changes locally so they survive until
            // the contribution channel is connected and drained.
            if !channel_published {
                ctx.publish_service::<dyn cog_core::ChangeSink>(Arc::new(
                    crate::pending_changes::PendingChangeSink,
                ));
                info!("contribution channel not ready; generated changes stage to pending dir");
            }
        }

        // Gitee 与 GitHub 地位平等：issue 即外部意图进化入口。策略（分诊
        // 标签/澄清对话/自动合并）继承 github_integration，平台字段由
        // gitee_integration 覆盖。Gitee 暂无开放 CI API 与 ChangeSink，
        // 发现循环承担 scan→triage→clarify→submit 全链。
        if gitee_config.enabled {
            match crate::gitee_provider(&gitee_config, http.clone()) {
                Ok(provider) => {
                    let mut loop_cfg = config.clone();
                    loop_cfg.enabled = true;
                    loop_cfg.repo = gitee_config.repo.clone();
                    loop_cfg.base_branch = gitee_config.base_branch.clone();
                    loop_cfg.poll_interval_secs = gitee_config.poll_interval_secs;
                    loop_cfg.max_issues_per_scan = gitee_config.max_issues_per_scan;
                    self.gitee = Some((loop_cfg, Arc::from(provider)));
                    info!(repo = %gitee_config.repo, "Gitee integration initialized");
                    // Gitee 无开放 CI API：CI 信号按 trait 默认降级为空，
                    // merge 决策的 require_ci_pass 在 Gitee PR 上恒不自动
                    // 合并（保守方向），issue/评论驱动不受影响。
                    info!("Gitee 侧无开放 CI API，CI 失败信号按 trait 默认降级（返回空），issue/评论驱动不受影响");
                }
                Err(e) => {
                    warn!(error = %e, "Gitee provider unavailable; integration inactive");
                }
            }
        }
        Ok(())
    }

    async fn start(&self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        // 发现循环的租约：由持有共用库的插件发布，没有共用库时为空——那时每
        // 个副本都照旧自己扫自己的（单副本部署正是要这样）。
        let lease_role = ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>();
        let orchestrator = ctx.consume_service::<dyn cog_core::OrchestratorControl>();
        let reflection = ctx.consume_service::<dyn cog_core::ReflectionEngine>();
        if reflection.is_none() {
            info!(
                "GitHubPlugin: no reflection engine; the landing CI watch still rolls back and re-drives a red commit, but records no reflection for it"
            );
        }
        // 池全灭时 supervisor 只暂停 LLM 依赖型任务；发现循环每轮入口据此跳过，
        // 不再发注定失败的 LLM 请求。gate 由 supervisor 插件发布，可选。
        let gate = ctx.consume_service::<dyn cog_core::SchedulerGate>();
        // 外部发现的到达与接手要落到同一条流上：写口与落地通道用的是同一份。
        let events = ctx.consume_service::<dyn cog_core::EventStore>();
        if gate.is_none() {
            info!("GitHubPlugin: no scheduler gate; discovery rounds run unconditionally");
        }
        // 同一个池读数也供这里判"按上游确定性失败开的退避窗，前提还在不在"：
        // 闸门说的只是"现在让不让干"，而一条被压住的意图等的是"上游有没有好"，
        // 那是池的实证纪元答的问题。两个消费方共用同一个来源，不各自读一遍 Redis。
        let pool = ctx.consume_service::<dyn cog_core::LlmPoolStatusSource>();
        if pool.is_none() {
            info!(
                "GitHubPlugin: no LLM pool status source; backoff windows run to their own expiry"
            );
        }
        // 本 crate 是传感器/执行器，绝不直连 LLM。语义可行动性判定经直接交接面
        // 交给名册上的常驻员工；无交接面时 triage 退回本地规则启发式。
        let work_handoff = Arc::new(cog_core::LateService::<
            dyn cog_core::contract::work_item::WorkItemHandoff,
        >::new(ctx.clone()));
        if orchestrator.is_none() {
            info!("GitHubPlugin: no orchestrator; intent assessment falls back to local rules heuristic");
        }
        // 落地失败的计数去处。在这里取而不是 init 时：storage 插件的层在 github
        // 之后（github 不 require 任何插件），init 阶段服务表里还没有它。取不到就
        // 只有日志，不改变落地行为。
        if let (Some(channel), Some(metrics)) = (
            self.channel.as_ref(),
            ctx.consume_service::<dyn cog_core::MetricsBackend>(),
        ) {
            channel.attach_metrics(metrics);
        }
        // 落地提交红了以后，它失败的那些文件自己申报的原则就是被违反的原则。这一条
        // 也在这里取而不是 init 时，理由同上：原则账由 storage 的层发布，取不到就只
        // 留日志，落地行为一个字不变。
        if let Some(channel) = self.channel.as_ref() {
            match ctx.consume_service::<dyn cog_core::PrincipleLedgerStore>() {
                Some(ledger) => {
                    channel.attach_principle_ledger(ledger);
                    tracing::info!(
                        "a red landing's failing files will have their declared principles \
                         queued as refusals"
                    );
                }
                // Said out loud rather than passed over: without the ledger a red landing
                // queues nothing at all, and a queue that is never fed reads exactly like
                // a tree whose failures declare no principle.
                None => tracing::warn!(
                    "the principle ledger was not published before this plugin started; a \
                     red landing's refused principles will not be queued"
                ),
            }
        }

        let (tx, rx) = tokio::sync::watch::channel(false);
        let mut handles: Vec<tokio::task::JoinHandle<()>> = Vec::new();

        // 落地提交的 CI 监视与发现循环彼此独立：发现循环可能因 discovery_mode
        // 不启动（纯事件入口且未配 secret 等），但已经落到主分支上的提交依然
        // 必须有人盯 CI，否则红了没人撤销。
        if let Some(channel) = self.channel.clone() {
            handles.push(spawn_landing_watch(
                channel.clone(),
                reflection.clone(),
                orchestrator.clone(),
                channel.ci_poll_interval_secs(),
                self.shutdown.clone(),
            ));
            info!("landing CI watch started");
        }

        // discovery_mode 由 github_integration 承载，Gitee 继承同一策略。
        let loop_cfg = self
            .config
            .clone()
            .or_else(|| self.gitee.as_ref().map(|(c, _)| c.clone()))
            .unwrap_or_default();

        // 非属主进程不建发现循环。落地监视（上面已起）不在此列：它盯的是本进程
        // 自己推上去的提交，两个进程各有各的工作树与落盘记录。句柄照常登记，
        // 否则这条早退会把已经起好的监视一并丢掉。
        if !loop_cfg.discovery_enabled {
            info!("discovery loops not started: this process does not own discovery");
            self.store_loops(tx, handles);
            return Ok(());
        }

        // GitHub / Gitee 两个平台的 discovery loop 集中创建，轮询与事件
        // 入口共享同一实例（事件驱动与周期兜底互补）。
        let mk_loop = |config: &crate::config::GitHubIntegrationConfig,
                       provider: &Arc<dyn CodePlatformProvider>|
         -> SharedLoop {
            let triage = crate::triage::IssueTriage::rules_only();
            let mut loop_ = crate::discovery_loop::GitHubDiscoveryLoop::new(
                provider.clone(),
                triage,
                config.clone(),
                orchestrator.clone(),
                reflection.clone(),
            );
            if let Some(gate) = gate.clone() {
                loop_ = loop_.with_gate(gate);
            }
            if let Some(pool) = pool.clone() {
                loop_ = loop_.with_pool_status_source(pool);
            }
            if let Some(events) = events.clone() {
                loop_ = loop_.with_events(events);
            }
            loop_ = loop_.with_work_handoff(work_handoff.clone());
            Arc::new(tokio::sync::Mutex::new(loop_))
        };
        let github_shared = match (&self.config, &self.provider) {
            (Some(c), Some(p)) => Some(mk_loop(c, p)),
            _ => None,
        };
        let gitee_shared = self.gitee.as_ref().map(|(cfg, p)| mk_loop(cfg, p));
        if github_shared.is_none() && gitee_shared.is_none() {
            self.store_loops(tx, handles);
            return Ok(());
        }

        let mode = loop_cfg.discovery_mode.as_str();
        let use_polling = mode == "polling" || mode == "both";
        let use_events = mode == "events" || mode == "both";
        if !use_polling && !use_events {
            warn!(
                mode,
                "discovery_mode 无法识别（polling/events/both），集成不启动"
            );
            self.store_loops(tx, handles);
            return Ok(());
        }

        if use_polling {
            if let (Some(shared), Some(cfg)) = (github_shared.clone(), self.config.clone()) {
                handles.push(spawn_polling_loop(
                    "github",
                    shared,
                    cfg.poll_interval_secs,
                    lease_role.clone(),
                    self.shutdown.clone(),
                ));
                info!("GitHub discovery polling loop started");
            }
            if let Some(shared) = gitee_shared.clone() {
                let interval = self
                    .gitee
                    .as_ref()
                    .map(|(c, _)| c.poll_interval_secs)
                    .unwrap_or(300);
                handles.push(spawn_polling_loop(
                    "gitee",
                    shared,
                    interval,
                    lease_role.clone(),
                    self.shutdown.clone(),
                ));
                info!("Gitee discovery polling loop started");
            }
        }

        if use_events {
            let webhook_cfg = loop_cfg.webhook.clone();
            if webhook_cfg.gateway_verified {
                // 网关验签模式：平台签名在安全网关完成，本进程只验内部
                // HMAC，GitHub 与 Gitee 事件共用同一入口。
                match crate::webhook::resolve_secret(cog_core::env::WEBHOOK_INTERNAL_SECRET) {
                    Some(secret) => {
                        let state = crate::webhook::VerifiedWebhookState {
                            github_loop: github_shared.clone(),
                            gitee_loop: gitee_shared.clone(),
                            internal_secret: secret.into(),
                        };
                        let port = webhook_cfg.port;
                        let github_path = webhook_cfg.path.clone();
                        let gitee_path = crate::webhook::GITEE_WEBHOOK_PATH.to_string();
                        let rx = rx.clone();
                        handles.push(tokio::spawn(async move {
                            if let Err(e) = crate::webhook::run_verified_webhook_server(
                                state,
                                port,
                                github_path,
                                gitee_path,
                                rx,
                            )
                            .await
                            {
                                warn!(error = %e, "verified webhook server exited");
                            }
                        }));
                        info!(
                            port,
                            "verified webhook event entry started (GitHub + Gitee)"
                        );
                    }
                    None => {
                        // 无内部 secret 启动事件入口等于接受伪造事件 —— 拒绝启动。
                        warn!(
                            "COGNEVA_WEBHOOK_INTERNAL_SECRET 未配置，网关验签事件入口不启动（fail-closed）"
                        );
                    }
                }
            } else if let Some(shared) = github_shared.clone() {
                // legacy 直连验签（仅 GitHub），供未迁网关的部署使用。
                match crate::webhook::resolve_secret(&webhook_cfg.secret_env) {
                    Some(secret) => {
                        let state = crate::webhook::WebhookState {
                            discovery_loop: shared,
                            secret: secret.into(),
                        };
                        let port = webhook_cfg.port;
                        let path = webhook_cfg.path.clone();
                        let rx = rx.clone();
                        handles.push(tokio::spawn(async move {
                            if let Err(e) =
                                crate::webhook::run_webhook_server(state, port, path, rx).await
                            {
                                warn!(error = %e, "GitHub webhook server exited");
                            }
                        }));
                        info!(port, "GitHub webhook event entry started (legacy direct)");
                    }
                    None => {
                        // 无 secret 启动 webhook 等于接受伪造事件 —— 拒绝启动。
                        warn!(
                            secret_env = %webhook_cfg.secret_env,
                            "GitHub webhook secret 未配置，事件入口不启动（fail-closed）"
                        );
                    }
                }
            }
        }

        self.store_loops(tx, handles);
        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        // 先触发循环的停止信号，再停 HTTP 服务、再兜底 abort：顺序决定读数——
        // 信号在后的话，被 abort 的循环先一步跑到 Drop，那次结束没有任何东西
        // 能证明是"被要求停的"，于是每次干净关机都会给每个循环记一次死亡。
        self.shutdown.trigger();
        if let Ok(mut guard) = self.loop_state.lock() {
            if let Some(state) = guard.take() {
                cog_core::ignore_lost!(state.shutdown_tx.send(true));
                for handle in state.handles {
                    handle.abort();
                }
            }
        }
        info!("GitHubPlugin shutdown");
        Ok(())
    }
}

/// Static plugin descriptor used by the generated plugin registry.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "github",
    // Every provider here makes its calls through the published HTTP client,
    // so the net plugin has to have run its init first.
    requires: &["net"],
    // 池全灭时按 SchedulerGate 跳过 LLM 依赖轮次；supervisor 缺席也能跑。
    optional_requires: &["supervisor"],
    factory: || Box::new(GitHubPlugin::new()),
};

#[cfg(test)]
mod tests {
    use super::*;

    /// 声明的周期原样回来；只有 0 被点名拒绝，而不是被换成一个没人声明的数。
    #[test]
    fn a_declared_cadence_survives_and_zero_is_refused() {
        assert_eq!(
            declared_cadence("github_integration.poll_interval_secs", 45).unwrap(),
            45,
            "声明的节拍不许被改写"
        );
        let refused = declared_cadence("github_integration.poll_interval_secs", 0)
            .expect_err("0 秒是忙等，不是一条节拍");
        assert!(
            refused
                .to_string()
                .contains("github_integration.poll_interval_secs"),
            "拒绝要点名是哪一格：{refused}"
        );
    }

    /// 声明的尝试次数原样回来；0 次被点名拒绝，而不是被换成一次。
    #[test]
    fn a_declared_attempt_count_survives_and_zero_is_refused() {
        assert_eq!(
            declared_at_least_once("github_integration.landing_policy.max_land_attempts", 3)
                .unwrap(),
            3,
            "声明的次数不许被改写"
        );
        let refused =
            declared_at_least_once("github_integration.landing_policy.max_land_attempts", 0)
                .expect_err("0 次等于这件事从不发生");
        assert!(
            refused
                .to_string()
                .contains("github_integration.landing_policy.max_land_attempts"),
            "拒绝要点名是哪一格：{refused}"
        );
    }
}
