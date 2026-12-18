//! Cogneva binary entry point.
//! Parses the command line (`cogneva::cli`) and dispatches to one entry point.

use cogneva::cli::{Command, USAGE};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 依赖树里 ring 与 aws-lc-rs 同时存在，rustls 0.23 无法自动选定
    // CryptoProvider，首次 TLS 调用会 panic——必须在任何 TLS 使用之前安装。
    // install_default 仅在本进程已装过 provider 时返回 Err；那同样是可用的
    // provider，因此忽略结果，不阻断启动。
    cog_core::ignore_lost!(rustls::crypto::ring::default_provider().install_default());

    // 构建标签加 git 修订，唯一标识本进程跑的代码状态：一条只告实例的
    // 告警（如 background_loop_stalled 按 loop 名、按 pod 各自判定）要能
    // 对回确切版本。走 stderr 而非 tracing：各命令路径的 subscriber 尚未
    // 装上，这里打 tracing 多半会被丢，而容器运行时收 stderr；stdout 上
    // 的 --help/--version/探针输出不变。
    eprintln!(
        "cogneva starting: version {} (rev {})",
        cogneva::build_info::VERSION_ID,
        cogneva::build_info::GIT_REVISION
    );

    // 容器入口即 PID 1，孤儿进程只会被落到这里；这是唯一能收集它们的进程
    // （git 为本地远端起的 sh -c git-upload-pack 就是这类孤儿）。子命令无关：
    // 三个常驻模式都以 PID 1 身份跑，非 PID 1 时该函数直接返回。
    cog_observability::process_zombies::start_orphan_reaper();

    let command = match Command::parse(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(unknown) => {
            // Anything we do not recognize must stop here. Falling through used to
            // start the whole application, so `--help` answered with a plugin
            // initialization error and `--health-check` with a port conflict.
            eprintln!("cogneva: unrecognized argument: {unknown}");
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };

    // 常驻模式把自己的进程表推给网关：屏上那一格「容器里跑着什么」只有容器自己
    // 答得上来（见 `process_report` 模块头注）。一次性的子命令不报——它们还没报完
    // 就退出了，报上去的是一张已经过时的表。
    //
    // 沙箱执行器不报：它的出站面是收紧过的（只够到安全网关、集群 DNS 与 443），
    // 要让它报就得给那个 Pod 加一条到主应用内部面的放行——那是给跑不可信代码的
    // 容器开一条写路径，比屏上少一格读数贵得多。它的容器在屏上显示「不报」。
    if matches!(
        command,
        Command::Run
            | Command::SecurityGateway
            | Command::BatchEdit
            | Command::VolumeWalker
            | Command::HostLedger
            | Command::ClaimStore
    ) {
        cogneva::process_report::spawn();
    }

    // 独立模式的日志订阅者由此处装，而不是由各入口自己装。理由是依赖方向：
    // 这些入口分别住在 cog-reflection / cog-extension 里，而组件之间只许依赖
    // cog-core，让它们各自去够 cog-observability 就是把星形图连成格子。装配层
    // 本来就负责「把零件接起来」，装订阅者正是这件事。
    //
    // 装在这里还有一个顺序上的好处：入口函数里的第一行之前的一切——参数解析、
    // 配置加载、根目录不可用这类判断——此前发生在订阅者装上之前，落进 no-op
    // 默认订阅者，容器日志里只剩 main.rs 那句 eprintln。挪到这里，这些行就有了。
    //
    // 只给常驻与一次性 Job 模式装：其余子命令的标准输出是协议本身（MCP 的
    // JSON-RPC、评测表的表格），一个默认写标准输出的订阅者会把它们污染。
    if let Some(service) = standalone_log_service(&command) {
        // 出站 HTTP 客户端由装配层造：实现住在 cog-net，而组件之间只许依赖
        // cog-core。这些模式不挂 cogneva.json，`HttpClientConfig::load` 读不到时
        // 退回默认值——它们唯一要够到的地址，是自己的 env 里那个 Loki 端点。
        let make_client = || {
            let config = cog_net::HttpClientConfig::load()
                .map_err(|e| format!("HTTP 客户端配置读不出来: {e}"))?;
            let client = cog_net::ReqwestHttpClient::from_config(&config)
                .map_err(|e| format!("HTTP 客户端造不出来: {e}"))?;
            Ok(std::sync::Arc::new(client) as std::sync::Arc<dyn cog_core::HttpClient>)
        };
        if matches!(command, Command::RenderManifests) {
            // 这条命令的 stdout 就是交付流，一行日志就会让 `kubectl apply -f -`
            // 解析失败；诊断行走同一个容器的 stderr，流保持逐字节干净。
            cog_observability::logs::init_from_env_to_stderr(service, make_client);
        } else {
            cog_observability::logs::init_from_env(service, make_client);
        }
    }

    // 原则语料：配置了三样（包 key、原文哈希、发布公钥）就装载；装不成就空着
    // 启动——生成侧拿不到未经验签的内容，这是失败关闭。
    if matches!(command, Command::Run | Command::SecurityGateway) {
        match cogneva::principle_corpus::load_and_install().await {
            Ok(Some(count)) => tracing::info!(principles = count, "principle bundle loaded"),
            Ok(None) => tracing::info!("no principle bundle configured"),
            Err(error) => tracing::error!(
                error = %error,
                "principle bundle refused; the generator starts without one"
            ),
        }
    }

    match command {
        // 完整应用（无参数时的默认行为）。
        //
        // 死因在交给 `main` 之前先写进容器终止消息：从这里往上，失败只剩 stdout 可走，
        // 而 stdout 随 Pod 一起消失（回滚时它被删，Loki 也没在收主应用的日志）。终止
        // 消息由 kubelet 收进 Pod 状态，滚动端判死那一刻正在读那一面，于是这一轮为什么
        // 没起来能一路走到滚动记录里。写不进去不影响这次失败本身的交付。
        Command::Run => match cogneva::run_app().await {
            Ok(()) => Ok(()),
            Err(e) => {
                cogneva::startup_guard::record_failure(&*e);
                Err(e)
            }
        },
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Version => {
            // The build label, not the declared version: the declared version is
            // shared by every commit since the last release, so printing it here
            // makes two different code states answer to one name.
            println!(
                "cogneva {} (rev {})",
                cogneva::build_info::VERSION_ID,
                cogneva::build_info::GIT_REVISION
            );
            Ok(())
        }
        // 镜像 HEALTHCHECK 调用的探针：只探本进程的 HTTP 端口，不启动应用。
        Command::HealthCheck => cogneva::health_check::run(),
        // 独立安全网关模式（渲染器产出的 gateway Deployment 启动命令）。
        // 上游池在 GatewayConfig::from_env 内解析：无厂商兼容画像的上游
        // （detect_compat 查无此 host）启动即警告，兜底画像放行 newest-OpenAI
        // 字段会让不认这些字段的端点首字节前 400（ark.cn-beijing.volces.com
        // 实证），而池读数对此按设计不动，启动日志是早于告警的那条线索。
        Command::SecurityGateway => {
            // 出站客户端在这里造：装配层认实现（cog-net），安全网关只认
            // `cog_core::HttpClient` 契约。造在这里而不是网关里，是因为网关
            // 这一层没有理由知道本进程用的是哪个 HTTP 实现。
            let http_client: std::sync::Arc<dyn cog_core::HttpClient> = std::sync::Arc::new(
                cog_net::ReqwestHttpClient::from_config(&cog_net::HttpClientConfig::load()?)?,
            );
            // 跨进程池状态的键值面同理由这里造：独立网关模式没有插件上下文可
            // 消费，而"用哪个实现"是本进程的事实，不该由网关那一层去链一个驱动。
            let gateway_config = cog_gateway::security_gateway::SecurityGatewayConfig::from_env();
            let key_value = cogneva::assembly::infra::key_value_store_from_url(
                gateway_config.redis_url.as_deref(),
            );
            // 按任务预算的门由装配层造：判定与记账的实现在 cog-quota，执行点在
            // 网关的 LLM 代理路径上，两侧只认 core 的契约（`TaskBudgetGate`）。
            // 没有键值面时交 `None`——那时预算无处落账，判定也就无从谈起。
            let task_budget: Option<std::sync::Arc<dyn cog_core::TaskBudgetGate>> =
                key_value.as_ref().map(|store| {
                    std::sync::Arc::new(cog_quota::TaskBudgetManager::new(store.clone()))
                        as std::sync::Arc<dyn cog_core::TaskBudgetGate>
                });
            // 按人、按工作区的当日额度用同一份存储、同一个五级层级管理器：上限由主
            // 应用那边的管理面写进 `quota:user:limits:<id>` 与 `quota:ws:limits:<id>`，
            // 判定与记账发生在这条代理路径上；工作区那一级的标识来自任务图，所以这条
            // 路径还要能读账本。两个进程必须指向同一个键值面，否则上限写在一处、账记
            // 在另一处，读出来就是「有上限但没人撞过」。没有键值面时交 `None`：无从
            // 判定就不判。
            let owner_budget: Option<std::sync::Arc<dyn cog_core::HierarchyManager>> =
                key_value.as_ref().map(|store| {
                    std::sync::Arc::new(cog_quota::HierarchyManager::from_store(store.clone()))
                        as std::sync::Arc<dyn cog_core::HierarchyManager>
                });
            // 厂商相容画像表同理：表是 provider crate 的，网关只按契约问。
            let provider_compat: std::sync::Arc<dyn cog_core::ProviderCompatTable> =
                std::sync::Arc::new(cog_llm::utils::compat::CompatImages);
            // 观测面同理由装配层造：metrics / 告警 / 计量 / 分析 / 卷占用各自的
            // 实现在 cog-observability 与 cog-storage 里，网关只按 core 的契约用。
            // 日志订阅者与卷走查也在这里装上——独立网关模式下没有插件上下文。
            let observability =
                cogneva::gateway_observability::assemble(&gateway_config, &http_client).await;
            cog_gateway::security_gateway::run(
                gateway_config,
                Some(cogneva::build_info::GIT_REVISION),
                http_client,
                key_value,
                task_budget,
                owner_budget,
                Some(provider_compat),
                observability.pool,
                observability.volume_footprint,
                // 流式正文的落点：装配层连的库与账本、告警、池读数是同一个。
                observability.body_store,
            )
            .await
        }
        // 独立沙箱执行器模式（渲染器产出的 sandbox-executor StatefulSet 启动命令）。
        Command::SandboxExecutor => cog_extension::command_server::run_from_env().await,
        // 卷占用走查：挂在只由第三方进程写入的卷上的边车，把该卷的盘上字节发布成
        // 卷族序列（渲染器产出的 cluster-registry volume-walker 容器）。
        // 生成侧在装配层：agent、工具、模型入口都由这里与主应用同一套构造函数造出来，
        // 产品自己那条路（`cog_orchestrator::batch_edit`）只留判词、组请求与循环。
        Command::BatchEdit => cogneva::batch_edit_agent::run_from_env().await,
        Command::ChatRebuild => cogneva::chat_rebuild::run_from_env().await,
        Command::RosterRebuild => cogneva::roster_rebuild::run_from_env().await,
        Command::LedgerImport => cogneva::ledger_import::run_from_env().await,
        Command::ArchiveEvents => cogneva::archive_events::run_from_env().await,
        Command::PutObject => cogneva::put_object::run_from_env().await,
        Command::ArchiveFacts => cogneva::archive_facts::run_from_env().await,
        Command::Keys => cogneva::keys::run_from_env().await,
        Command::TableCensus => cogneva::table_census::run_from_env(),
        Command::ChangeDivergence => cogneva::change_divergence::run_from_env().await,
        Command::ChangeLedgerParity => cogneva::change_ledger_parity::run_from_env().await,
        Command::CacheMisses => cogneva::cache_misses::run_from_env().await,
        Command::CellPlan => cogneva::cell_plan::run_from_env(),
        Command::BuildPlans => cogneva::build_plan_readings::run_from_env().await,
        Command::LandingStates => cogneva::landing_states::run_from_env().await,
        Command::TableDigest => cogneva::table_digest::run_from_env().await,
        Command::TableDiff => cogneva::table_digest::diff_from_env().await,
        Command::TableCopy => cogneva::table_copy::run_from_env().await,
        Command::TableSwap => cogneva::table_swap::run_from_env().await,
        Command::DbPressure => cogneva::db_pressure::run_from_env().await,
        // 判词的退出码就是结局：0 没事、2 该切、3 判了一半（「量不到」不许读成「没事」）。
        Command::StoragePressure => {
            let code = cogneva::storage_pressure::run_from_env().await?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Command::UsageParity => cogneva::usage_parity::run_from_env().await,
        Command::TokenFaces => cogneva::token_faces::run_from_env().await,
        Command::BatchPlan => cog_orchestrator::batch_plan::run_from_stdin().await,
        Command::Ledger => {
            // 五格住在任务图里时，这一侧要有库连接才读得到（文件退役之后，这是
            // 推前门与编辑门唯一的那本书）。连接不上不是 0 条：由调用它的动作说。
            let backend = ledger_state_backend().await;
            // 开轮之前先让平台的批计划器判这一批（流程第 4 步）：定批是固定程序，
            // 计划站不住就不该开出一条轮——一套验证付在这一批上，而这一批不成立。
            if std::env::args().nth(2).as_deref() == Some("open") {
                match ledger_batch_holds(backend.as_deref()).await {
                    Ok(0) => println!("ledger: 台账里没有未完成的待办。"),
                    Ok(n) => println!("ledger: 这一批的计划成立（{n} 条，两种验收形状）。"),
                    Err(defect) => {
                        eprintln!("ledger: 这一批不成立，开不出轮：{defect}");
                        std::process::exit(1);
                    }
                }
            }
            // 事件流那本书：台账不在 git 里时（平台自己的变更账）由这条流来钉。
            // 连接不上只是这本书不可用，git 那本书照常；「读不到」由调用它的那个动作说。
            let events = ledger_round_events().await;
            std::process::exit(
                cog_collaboration::actors::ledger::run(events, backend.as_deref()).await,
            )
        }
        Command::VolumeWalker => cogneva::volume_walker::run_from_env().await,
        // 宿主账本的拆解面：每节点一个只读进程，把宿主 cgroup v2 的三个 slice 各按
        // anon / file 拆开（渲染器产出的 host-ledger DaemonSet 启动命令）。
        Command::HostLedger => cogneva::host_ledger::run_from_env().await,
        // 进程采集器：每节点一个，带 hostPID 读宿主 cgroup 树，把**每个**容器实例
        // 里跑着什么报给网关（deploy 里那条 process-census DaemonSet 的启动命令）。
        // 没有它，第三方镜像容器的进程表就没人报，屏上那一格读作「里面没有进程」。
        Command::ProcessCensus => cogneva::process_census::run_from_env().await,
        // 卷账的全集面：每节点一个进程，走查宿主存储根下的每个 claim 目录，把谁也
        // 没挂上的卷（数据库/缓存/队列/对象存储/监控自身的盘）也纳入账
        // （渲染器产出的 claim-store DaemonSet 启动命令）。
        Command::ClaimStore => cogneva::claim_store::run_from_env().await,
        // 启动前配置与依赖校验（审计 Phase 2 任务 2.5）。
        Command::ValidateConfig => cogneva::validate_config::run().await,
        // 主线跟踪自动部署的滚动端：独立 Job Pod 内执行，四部署门禁滚动，
        // 任一失败反向回滚 prev tag（进程本身跑在新镜像里，顺带 smoke test）。
        Command::MainlineRollout => cog_reflection::run_rollout_cli().await,
        // 撤回一条已交付的 rev：只写部署器的钉，改集群的仍是部署循环那一条路径。
        Command::MainlineUndeliver => cog_reflection::run_undeliver_cli().await,
        // 渲染器的交付流：本次交付要 apply 的对象，一条 `kubectl apply -f -` 读完。
        Command::RenderManifests => cogneva::render_manifests::run_from_env().await,
        // 一条变更的一次执行：独立 Job Pod 内执行，apply → 验证 → 提交 → release
        // 构建 → 暂存二进制，判定写回共享卷上的结果文件，进程退出即结束。
        Command::ExecuteChange => cog_reflection::change_execution::run_execute_change_cli().await,
        // 数据面备份与恢复：CronJob 每日打包，换机/重装由一次性恢复 Job 消费。
        Command::Backup => cogneva::backup::run_backup_from_env().await,
        // writer 站的 registry 卷在 writer 节点上是 local-path RWO，现有备份
        // CronJob 在进化 Pod 的节点上挂不到它；这一条在 writer 本节点的 Job 里
        // 把整棵 content-addressed store 流式写进同一节点的对象存储。
        Command::RegistryBackup => cogneva::registry_backup::run_from_env().await,
        // 备份包按 manifest 核摘要、字节数与文件数后解到空目录；路径穿越与
        // 非普通文件在落盘前拒绝，供 A37 的恢复演练使用。
        Command::RegistryRestore => cogneva::registry_restore::run_from_env().await,
        Command::Restore => cogneva::backup::run_restore_from_env().await,
        // 恢复演练：把最新一个包装进一个跑完迁移的空库，逐表对数、把账行与源库
        // 逐格比，然后删库。跑在独立的 CronJob 里，所以源库哪怕连不上也不影响
        // 主应用——但它必须连得上才谈得上演练。
        Command::BackupDrill => cogneva::backup::run_drill_from_env().await,
        Command::EvolutionStandbyReconcile => cogneva::evolution_standby::reconcile_from_env()
            .await
            .map_err(|e| e.into()),
        Command::WalArchiveServer => cogneva::pg_wal_archive::run_from_env().await,
        Command::PgBasebackupShip => cogneva::pg_wal_archive::ship_basebackup_from_env().await,
        Command::RestorePgPhysical => cogneva::backup::run_restore_pg_physical_from_env().await,
        Command::BackupWorkerCopy => {
            cogneva::pg_wal_archive::copy_backup_to_worker_from_env().await
        }
        Command::ObjectReplicator => cogneva::object_replicator::replicate_objects_from_env().await,
        Command::ObjectReplicatorRestore => {
            cogneva::object_replicator::restore_objects_from_env().await
        }
        Command::GitMirrorUpload => {
            cogneva::object_replicator::upload_git_mirror_bundle_from_env().await
        }
        // 指标三张累加表的重建：它们是投影，真源是 Prometheus。样本日志不是来源——
        // 保留窗口会把旧样本清掉，实测 500 条累加里 469 条已经对不上日志。
        Command::RebuildMetricProjections => {
            cogneva::metric_projection_rebuild::run_from_env().await
        }
        // 历史记录文件的导入：这一步之后盘上那份 `<id>.json` 就没有读者了，
        // 队列的正本是事件流。
        Command::ImportChangeRecords => cogneva::import_change_records::run_from_env().await,
        // 一条变更的 diff 从队列导出：盘上那份只是工件，导出要带得出水位。
        Command::ExportChangeDiff => {
            let argv: Vec<String> = std::env::args().collect();
            cogneva::export_change_diff::run_from_args(&argv).await
        }
        // Torn AOF tail repair: runs in the redis Pod's init container, which is
        // what moves "a host that died uncleanly means truncating the AOF by
        // hand" onto the startup path.
        Command::RepairAof => cogneva::aof_repair::run_from_args(),
        // 主表对比实验：一条命令跑「数据根 × 基准 × 外壳 × 种子」，输出带 pins 的表。
        // 缺上游或缺平台时它照样出表，但把缺什么写进表里并以非零退出——「这一格是 0 分」
        // 与「这一列没跑成」在表里必须分得开。
        Command::EvalTable => cogneva::eval_table::run_from_args().await,
        Command::EvalCaseSubset => cogneva::eval_subset::run_from_args(),
        // 把本机的工具集按 MCP 协议交给一个外部 MCP 客户端：这条传输由客户端拉起
        // 本进程，标准输入输出就是协议本身，所以这条路上不许有别的输出。
        Command::McpServe => cogneva::mcp_serve::run_from_env().await,
        // 带外写者问一次的入口。退出码**就是**答案（0 拿到 / 1 不该写 / 2 没问成 /
        // 3 仲裁读不到 / 4 池读不到），所以这里显式 exit：走 `Err` 会被本函数末尾的
        // 错误路径统一折成 1，「不该写」与「这条命令失败了」就再也分不开。
        Command::WriteRole => std::process::exit(cogneva::write_role::run().await),
        // 面图的只读面（以及一次性导入）：与 write-role 同样从应用自己的配置读两端，
        // 因为调用方可能是没有平台令牌的宿主进程。
        Command::Governance => cogneva::governance::run_from_args().await,
        // 带外 worker 的任务面：读自己名下的任务、按租约开工、把结果发回同一条
        // results 流，完成与依赖调度仍由编排器那一份实现执行。
        Command::Work => cogneva::work::run_from_args().await,
        // 节点离网时只写本地 outbox；relay 是唯一持库连接、唯一重放的入口。
        Command::Outbox => cogneva::outbox::run_from_args().await,
        // 运行时原则账的一次性读写面：与 governance 同样直接开共享库，因为调用方
        // 可能是没有平台令牌的宿主进程，而账只有一本。
        Command::Principles => cogneva::principles_cli::run_from_args().await,
        Command::Wiki => cogneva::wiki_project::run_from_args().await,
        Command::WindowsService => {
            #[cfg(windows)]
            {
                cogneva::windows_service::run()
            }
            #[cfg(not(windows))]
            {
                Err("--service is only supported on Windows".into())
            }
        }
    }
}

/// The stream name for a command that runs as its own workload in the cluster.
///
/// The name is the workload's own, because it is what a reader filters on after
/// the pod is gone. `None` covers everything that is not a workload: the
/// assembled application and the gateway install their own logging through the
/// plugin assembly, and the stdout-protocol commands must not have a subscriber
/// writing into their output.
fn standalone_log_service(command: &Command) -> Option<&'static str> {
    STANDALONE_LOG_SERVICES
        .iter()
        .find(|(wired, _)| wired == command)
        .map(|(_, service)| *service)
}

/// Which command writes its logs under which stream name.
///
/// A table rather than a `match` arm set: the dispatch below is a `match` over
/// the same enum, and a second one makes every reader of the arms — including
/// the gates that resolve an arm's Rust path to the code it starts — read the
/// wrong one.
const STANDALONE_LOG_SERVICES: &[(Command, &str)] = &[
    // The workload's own name, declared once in the base for the one that the
    // object-name gate protects.
    (
        Command::SandboxExecutor,
        cog_core::topology::SANDBOX_EXECUTOR,
    ),
    (Command::VolumeWalker, "cogneva-volume-walker"),
    (Command::HostLedger, "cogneva-host-ledger"),
    (Command::ProcessCensus, "cogneva-process-census"),
    (Command::ClaimStore, "cogneva-claim-store"),
    (Command::MainlineRollout, "cogneva-mainline-rollout"),
    (Command::MainlineUndeliver, "cogneva-mainline-undeliver"),
    (Command::RenderManifests, "cogneva-render-manifests"),
    (Command::ExecuteChange, "cogneva-execute-change"),
    (Command::Backup, "cogneva-backup"),
    (Command::RegistryBackup, "registry-backup"),
    (Command::Restore, "cogneva-restore"),
    (Command::BackupDrill, "cogneva-backup-drill"),
];

/// `cogneva ledger` 的事件流书。没有配置库就是没有这本书（`None`），不是错误：
/// 台账在 git 里时根本用不到它。
async fn ledger_round_events() -> Option<std::sync::Arc<dyn cog_core::RoundEvents>> {
    let url = std::env::var(cog_core::env::DATABASE_URL).ok()?;
    let writer = std::env::var("COGNEVA_WRITER").unwrap_or_else(|_| "worker".to_string());
    match sqlx::PgPool::connect(&url).await {
        Ok(pool) => {
            let store: std::sync::Arc<dyn cog_core::RoundEvents> =
                std::sync::Arc::new(cog_storage::RoundEventStore::new(pool, writer));
            Some(store)
        }
        Err(e) => {
            eprintln!("ledger: 事件流连不上（{e}）；这一侧没有那本书");
            None
        }
    }
}

/// 五格住在任务图里时的读连接；没配库就是 `None`（文件那一侧照常）。
async fn ledger_state_backend() -> Option<std::sync::Arc<dyn cog_core::StateBackend>> {
    let url = std::env::var(cog_core::env::DATABASE_URL).ok()?;
    match sqlx::PgPool::connect(&url).await {
        Ok(pool) => Some(std::sync::Arc::new(cog_storage::PostgresStateBackend::new(
            pool,
        ))),
        Err(e) => {
            eprintln!("ledger: 任务图连不上（{e}）；五格只能从盘上读");
            None
        }
    }
}

/// 这一批交给 `LedgerBatchPlanner`，再按固定程序校一遍。返回的是计划站不住的那一句。
async fn ledger_batch_holds(backend: Option<&dyn cog_core::StateBackend>) -> Result<usize, String> {
    use cog_core::BatchPlanner;
    let view = cog_collaboration::actors::ledger::load_view(backend).await?;
    let batch: Vec<cog_core::BatchItem> = view
        .items
        .iter()
        .map(|i| cog_core::BatchItem {
            id: i.id.clone(),
            title: i.terminal.clone(),
            touches: view.touches.get(&i.id).cloned().unwrap_or_default(),
            item: i.clone(),
        })
        .collect();
    if batch.is_empty() {
        return Ok(0);
    }
    let plan = cog_orchestrator::action_planner::LedgerBatchPlanner::new()
        .plan_batch(&batch)
        .await
        .map_err(|e| e.to_string())?;
    plan.validate().map_err(|defect| format!("{defect:?}"))?;
    Ok(batch.len())
}
