//! Storage plugin — implements [`cog_core::SystemPlugin`].

use std::sync::Arc;
use tracing::{info, warn};

use crate::pools::{ConfigPool, ExplainPool, MessagesPool, RedisClient, UsersPool};

/// 读服务端连接数时拿一条连接的等待上限：5s。
///
/// 这条探针用的是单连接池，只跑一句 SHOW；池被占满说明数据库已经吃紧，
/// 5s 拿不到就按「读不到」处理，而不是跟着一起排队。
// cap: fixed — 探针用的是单连接池、只跑一句 SHOW；池满说明数据库已吃紧，拿不到就按「读不到」处理而不是跟着排队
// keep: 删掉后池满时探针跟着排队，把观测变成对库的压力；由「拿不到就按读不到处理」兜住
// wall: 等=单连接池里那条连接 / 等不到=这次探活读作「读不到」，不跟着一起排队——池满本身就是读数 / 续跑=能，下一拍再探
const CONNECTION_ACQUIRE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Keep trying the startup database operation until it succeeds or shutdown is
/// requested.
///
/// PostgreSQL is a separate Pod and may still be starting, or a worker-site
/// process's first acquire across the tunnel may exceed the request acquire
/// budget. A single failed startup attempt used to exit the process; the
/// startup probe budget is the measured outer bound that stops a pod whose
/// database never answers, so this loop adds no second, picked attempt count.
async fn retry_startup_connect<T, F, Fut>(
    retry_delay: std::time::Duration,
    shutdown: Option<&cog_core::ShutdownSignal>,
    mut attempt: F,
    mut on_error: impl FnMut(u64, &str),
) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut attempts = 0u64;
    loop {
        attempts += 1;
        match attempt().await {
            Ok(value) => return Ok(value),
            Err(detail) => {
                on_error(attempts, &detail);
                if let Some(signal) = shutdown {
                    tokio::select! {
                        // select-sleep: pace — 取消的是等待本身，一拍做的是重试前的退避；shutdown 分支接管退出
                        _ = tokio::time::sleep(retry_delay) => {}
                        _ = signal.wait() => {
                            return Err(format!(
                                "shutdown requested after {attempts} startup attempts: {detail}"
                            ));
                        }
                    }
                } else {
                    // Without a process lifecycle signal there is no outer
                    // startup budget to stop retrying; fail instead of looping
                    // forever (unit tests and library callers have no
                    // ShutdownSignal published).
                    return Err(detail);
                }
            }
        }
    }
}

/// Storage plugin that creates and publishes PostgreSQL pools and Redis client.
pub struct StoragePlugin {
    initialized: bool,
    /// Kept from `init` so `start` can spawn background tasks that need the
    /// database. The published pool handle is consumed by whoever needs it
    /// first, so a task started later cannot recover it from the context.
    pg_pool: Option<sqlx::PgPool>,
    /// The roles this deployment can contend over, built in `init` and kept
    /// for `start`'s loops. Published rather than only kept, because the loops
    /// that need a lease are not all in this plugin: whoever owns the shared
    /// database owns the arbitration, and everyone else reads it from here.
    lease_broker: Option<Arc<dyn cog_core::OwnerLeaseBroker>>,
    /// The retention loops' shared reading face, created and published in
    /// `init` because the scrape snapshot is taken there. A handle published
    /// from `start` is held by a live sweep and read by nobody, which is the
    /// same silent absence the sweeps exist to make visible. `start` attaches
    /// the capacity loop to this face.
    retention_readings: Option<Arc<cog_core::retention::RetentionReadings>>,
}

impl StoragePlugin {
    /// Create the storage plugin.
    pub fn new() -> Self {
        Self {
            initialized: false,
            pg_pool: None,
            lease_broker: None,
            retention_readings: None,
        }
    }
}

impl Default for StoragePlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for StoragePlugin {
    fn name(&self) -> &'static str {
        "storage"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if self.initialized {
            return Ok(());
        }

        // Snapshot all config values we need so we can drop the immutable borrow
        // before calling `ctx.publish` (which needs mutable borrow).
        let (
            db_url,
            strict_persistence,
            pg_max_connections,
            pg_min_connections,
            pg_acquire_timeout_secs,
            pg_idle_timeout_secs,
            redis_url,
            dag_workspace_id,
            raw_logger_config,
            _tier_migrator_enabled,
            data_dir,
            app_dir,
            storage_provider_config,
        ) = {
            let config = ctx.config();
            let db_url = std::env::var(cog_core::env::DATABASE_URL)
                .ok()
                .or_else(|| {
                    config
                        .providers
                        .db
                        .options
                        .get("connection")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .or_else(|| {
                    config
                        .providers
                        .pg
                        .options
                        .get("connection")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                });
            (
                db_url,
                config.system.strict_persistence,
                config.system.pg_max_connections,
                config.system.pg_min_connections,
                config.system.pg_acquire_timeout_secs,
                config.system.pg_idle_timeout_secs,
                config.dag_executor.redis_url.clone(),
                config.dag_executor.workspace_id.clone(),
                config.raw_logger.clone(),
                config.tier_migrator.enabled,
                config.app.data_dir.clone(),
                config.app.app_dir.clone(),
                config.providers.storage.clone(),
            )
        };

        // 归档冷段的装配槽：事件流先于对象后端发布，读面拿到槽的同一份引用，
        // 对象后端建好后把冷段来源填进去，旧游标续读就能跨归档月份。
        let event_log_cold_slot = std::sync::Arc::new(std::sync::OnceLock::<
            crate::postgres::event_log::ColdFacts,
        >::new());

        // ── PostgreSQL pools ──
        // The ceiling and the source that bound it, kept past the pool block so
        // the metrics backend can publish them once it exists. The value is
        // what the next reader needs: obeying the budget and not saying which
        // ceiling was in force leaves the fix's effect unreadable.
        let startup_shutdown = ctx
            .consume::<cog_core::ShutdownSignal>()
            .map(|s| (*s).clone());
        let startup_retry_delay = std::time::Duration::from_secs(pg_acquire_timeout_secs);
        let mut pg_pool_ceiling: Option<(u32, &'static str)> = None;
        let database_url_for_publishing = db_url.clone();
        let (users_pool, messages_pool, config_pool, explain_pool) = if let Some(url) = db_url {
            let migrations_dir = crate::migrate::migrations_dir(&app_dir);
            if strict_persistence {
                retry_startup_connect(
                    startup_retry_delay,
                    startup_shutdown.as_ref(),
                    || {
                        let url = url.clone();
                        let dir = migrations_dir.clone();
                        async move {
                            crate::migrate::Migrator::new(dir)
                                .run(&url)
                                .await
                                .map_err(|e| redact_error_text(&e.to_string(), &url))
                        }
                    },
                    |attempt, detail| {
                        warn!(
                            attempt,
                            "Database migration failed at startup (strict_persistence=true); retrying while the startup probe budget allows: {detail}"
                        );
                    },
                )
                .await
                .map_err(|e| {
                    cog_core::SFError::Config(format!(
                        "Database migration failed (strict_persistence=true): {e}"
                    ))
                })?;
                info!("Database migrations applied successfully");
            } else {
                match crate::migrate::Migrator::new(migrations_dir)
                    .run(&url)
                    .await
                {
                    Ok(()) => info!("Database migrations applied successfully"),
                    Err(e) => {
                        let detail = redact_error_text(&e.to_string(), &url);
                        warn!("Database migration failed: {}", detail);
                    }
                }
            }

            let users_url = url.clone();
            let messages_url = url.clone();
            let config_url = url.clone();
            let explain_url = url.clone();

            // The pools below all point at the same database, and each used to
            // take the configured ceiling. Four pools times the ceiling is one
            // process's local capacity, and every process sharing the server
            // multiplies that again: under a burst the pools try to open
            // connections the server will not accept, each caller waits out its
            // acquire timeout, and the reading says `pool timed out while
            // waiting for an open connection` while `pg_stat_activity` still
            // shows idle connections -- they belong to the other pools, and a
            // pool cannot borrow from its siblings. The number that binds is the
            // server's, divided among the processes and pools that share it; the
            // configured value is only an upper bound this may lower.
            let sharing_processes: u32 = std::env::var(cog_core::env::PG_SHARING_PROCESSES)
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(2);
            let pg_max_connections = match server_connection_ceiling(&url).await {
                Some((server_max, reserved)) => {
                    let derived = per_pool_ceiling(
                        server_max,
                        reserved,
                        sharing_processes,
                        POSTGRES_POOL_COUNT,
                    );
                    let (effective, source) = bound_and_source(pg_max_connections, derived);
                    pg_pool_ceiling = Some((effective, source));
                    info!(
                        "PostgreSQL connection budget: server max={} reserved={} sharing processes={} pools={} => {} per pool (configured ceiling {})",
                        server_max,
                        reserved,
                        sharing_processes,
                        POSTGRES_POOL_COUNT,
                        effective,
                        pg_max_connections
                    );
                    effective
                }
                None => {
                    warn!(
                        "PostgreSQL server connection ceiling unreadable; keeping the configured ceiling of {} per pool",
                        pg_max_connections
                    );
                    // Not a design choice but a blind spot: the derived bound
                    // was never computed, so this value says nothing about the
                    // server and must be alerted on differently from a
                    // configured ceiling that is deliberately lower.
                    pg_pool_ceiling = Some((pg_max_connections, "server_unreadable"));
                    pg_max_connections
                }
            };
            let pg_min_connections = pg_min_connections.min(pg_max_connections);

            async fn open_pool(
                u: String,
                pg_max_connections: u32,
                pg_min_connections: u32,
                pg_acquire_timeout_secs: u64,
                pg_idle_timeout_secs: u64,
            ) -> Result<sqlx::PgPool, String> {
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(pg_max_connections)
                    .min_connections(pg_min_connections)
                    .acquire_timeout(std::time::Duration::from_secs(pg_acquire_timeout_secs))
                    .idle_timeout(Some(std::time::Duration::from_secs(pg_idle_timeout_secs)))
                    // 连接回池之前无条件回滚：一个在事务中途被取消的 future 会把
                    // 带着事务（以及它持有的咨询锁）的连接还回池子，下一个借用者
                    // 便继承了那把锁。2026-12-11 实测：任务转移的工作区锁在持有者
                    // 被终止后，下一个等待者立刻拿到锁又停在同一处——锁跟着连接走。
                    // 事务外 ROLLBACK 只是一条警告，代价是一次往返。
                    .after_release(|conn, _meta| {
                        Box::pin(async move {
                            let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                            Ok(true)
                        })
                    })
                    .connect(&u)
                    .await
                    .map_err(|e| {
                        let redacted_url = redact_database_url(&u);
                        let detail = redact_error_text(&e.to_string(), &u);
                        format!("Failed to create PostgreSQL pool for {redacted_url}: {detail}")
                    })
            }

            #[allow(clippy::too_many_arguments)]
            async fn connect_pool(
                u: String,
                strict_persistence: bool,
                pg_max_connections: u32,
                pg_min_connections: u32,
                pg_acquire_timeout_secs: u64,
                pg_idle_timeout_secs: u64,
                retry_delay: std::time::Duration,
                shutdown: Option<&cog_core::ShutdownSignal>,
            ) -> Result<Option<sqlx::PgPool>, String> {
                if strict_persistence {
                    let pool = retry_startup_connect(
                        retry_delay,
                        shutdown,
                        || {
                            open_pool(
                                u.clone(),
                                pg_max_connections,
                                pg_min_connections,
                                pg_acquire_timeout_secs,
                                pg_idle_timeout_secs,
                            )
                        },
                        |attempt, detail| {
                            warn!(
                                attempt,
                                "PostgreSQL pool connect failed at startup (strict_persistence=true); retrying while the startup probe budget allows: {detail}"
                            );
                        },
                    )
                    .await?;
                    info!("PostgreSQL pool created: {}", redact_database_url(&u));
                    Ok(Some(pool))
                } else {
                    match open_pool(
                        u.clone(),
                        pg_max_connections,
                        pg_min_connections,
                        pg_acquire_timeout_secs,
                        pg_idle_timeout_secs,
                    )
                    .await
                    {
                        Ok(pool) => {
                            info!("PostgreSQL pool created: {}", redact_database_url(&u));
                            Ok(Some(pool))
                        }
                        Err(detail) => {
                            warn!("{detail}. Falling back to memory.");
                            Ok(None)
                        }
                    }
                }
            }

            let users_pool = connect_pool(
                users_url,
                strict_persistence,
                pg_max_connections,
                pg_min_connections,
                pg_acquire_timeout_secs,
                pg_idle_timeout_secs,
                startup_retry_delay,
                startup_shutdown.as_ref(),
            )
            .await
            .map_err(cog_core::SFError::Config)?;
            let messages_pool = connect_pool(
                messages_url,
                strict_persistence,
                pg_max_connections,
                pg_min_connections,
                pg_acquire_timeout_secs,
                pg_idle_timeout_secs,
                startup_retry_delay,
                startup_shutdown.as_ref(),
            )
            .await
            .map_err(cog_core::SFError::Config)?;
            let config_pool = connect_pool(
                config_url,
                strict_persistence,
                pg_max_connections,
                pg_min_connections,
                pg_acquire_timeout_secs,
                pg_idle_timeout_secs,
                startup_retry_delay,
                startup_shutdown.as_ref(),
            )
            .await
            .map_err(cog_core::SFError::Config)?;
            let explain_pool = connect_pool(
                explain_url,
                strict_persistence,
                pg_max_connections,
                pg_min_connections,
                pg_acquire_timeout_secs,
                pg_idle_timeout_secs,
                startup_retry_delay,
                startup_shutdown.as_ref(),
            )
            .await
            .map_err(cog_core::SFError::Config)?;

            // 所有池子指向同一个数据库；如果某个池子创建失败（连接抖动、
            // 超时），复用任意一个成功的池子，避免部分后端落盘、部分后端
            // 回退到内存的不一致状态。这是 self_evolution 任务持久化的关键。
            let any_pool = users_pool
                .as_ref()
                .or(messages_pool.as_ref())
                .or(config_pool.as_ref())
                .or(explain_pool.as_ref())
                .cloned();
            let users_pool = users_pool.or_else(|| any_pool.clone());
            let messages_pool = messages_pool.or_else(|| any_pool.clone());
            let config_pool = config_pool.or_else(|| any_pool.clone());
            let explain_pool = explain_pool.or_else(|| any_pool.clone());

            (users_pool, messages_pool, config_pool, explain_pool)
        } else {
            if strict_persistence {
                return Err(cog_core::SFError::Config(
                    "PostgreSQL DSN not configured (strict_persistence=true). Set COGNEVA_DATABASE_URL or providers.pg.options.connection".into()
                ));
            }
            warn!("PostgreSQL DSN not configured. Persistence backends will use memory fallback.");
            (None, None, None, None)
        };

        self.pg_pool = explain_pool.clone();

        // ── Where the database is, and what share of it one pool may take ──
        // Published as a value because the resolution above is one fact: a
        // crate that opens its own pool for its own tables has to land in the
        // same database as the backends, and a second copy of that order is a
        // second answer the day the first one changes. The ceiling rides along
        // for the same reason -- it is what the division of the server's
        // connections came out to, and a new pool picking its own size spends
        // from that division without reading it.
        ctx.publish_service(std::sync::Arc::new(cog_core::DatabaseEndpoint {
            url: database_url_for_publishing,
            pool_ceiling: pg_pool_ceiling
                .map(|(ceiling, _)| ceiling)
                .unwrap_or(pg_max_connections),
        }));

        // ── Running other stores' schema text ──
        // A store in another crate owns its statements and creates its own
        // tables at startup, but the two things an attempt needs from the
        // database -- giving its locks back instead of leaving a reader queued,
        // and replaying a batch that could not get them -- are this crate's
        // mechanism. Publishing it here keeps those stores off this crate's
        // dependency list while still running their schema the same way.
        if let Some(pool) = self.pg_pool.clone() {
            let runner: Arc<dyn cog_core::SchemaRunner> =
                Arc::new(crate::schema_ddl::PgSchemaRunner::new(pool));
            ctx.publish_service(runner);
        }

        // ── GuardAuditRecorder (PostgreSQL) ──
        if let Some(ref pool) = explain_pool.clone() {
            let recorder = crate::PostgresAuditRecorder::new(pool.clone());
            match recorder.init_schema().await {
                Ok(()) => {
                    info!("PostgresAuditRecorder initialized");
                    let recorder_dyn: Arc<dyn cog_core::GuardAuditRecorder> = Arc::new(recorder);
                    ctx.publish_service(recorder_dyn);
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(
                            format!("PostgresAuditRecorder init_schema failed (strict_persistence=true): {}", e)
                        ));
                    }
                    warn!(
                        "PostgresAuditRecorder init_schema failed: {}. Guard audit disabled.",
                        e
                    );
                }
            }
        }

        // ── Metrics backend (must happen before explain_pool is moved into ExplainPool) ──
        let metrics_backend: Arc<dyn cog_core::MetricsBackend> = if let Some(ref pool) =
            explain_pool.clone()
        {
            let backend = crate::PostgresMetricsBackend::new(pool.clone());
            match backend.init_schema().await {
                Ok(()) => {
                    info!("PostgresMetricsBackend initialized");
                    Arc::new(backend)
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(
                            format!("PostgresMetricsBackend init_schema failed (strict_persistence=true): {}", e)
                        ));
                    }
                    warn!(
                        "PostgresMetricsBackend init_schema failed: {}. Falling back to memory.",
                        e
                    );
                    Arc::new(crate::MemoryMetricsBackend::new())
                }
            }
        } else {
            if strict_persistence {
                return Err(cog_core::SFError::Config(
                    "PostgreSQL pool not available for MetricsBackend (strict_persistence=true)"
                        .into(),
                ));
            }
            Arc::new(crate::MemoryMetricsBackend::new())
        };
        ctx.publish_service(metrics_backend.clone());
        info!("StoragePlugin metrics backend published");

        // 待落地队列的写者：正本是事件流，候选是它的读数。没库的部署不挂——
        // 挂一份内存实现会让「重启后候选还在」变成一句没人在验的话，而队列的
        // 整个价值就是它活得过写它的进程。缺席在消费侧是一条具名日志。
        if let Some(pool) = self.pg_pool.clone() {
            let writer = format!(
                "{}@{}",
                cog_core::env::process_identity(|name| std::env::var(name).ok()),
                env!("CARGO_PKG_VERSION")
            );
            let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
            let mut seed = [0u8; 10];
            seed.copy_from_slice(&uuid::Uuid::new_v4().into_bytes()[..10]);
            let store = crate::postgres::change_candidate_store::PgChangeCandidateStore::new(
                pool.clone(),
                "agent:reflection",
                writer,
                "",
                cog_core::EventIdFactory::seeded(now_ms, seed),
            );
            ctx.publish_service::<dyn cog_core::ChangeCandidateStore>(std::sync::Arc::new(store));
            info!("StoragePlugin change candidate store published");

            // 一次调用 / 一次工具调用的事实落点：写入口只有这一处（`cogneva_event`
            // 一条 INSERT），所以在这里发布，而不是让每个消费者各造一个。
            let deployment = std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV)
                .unwrap_or_else(|_| "cogneva".to_string());
            // 调用事实走同一条流与同一个写口；不再单独发布按族的服务。
            // 工具调用事实走同一条流与同一个写口；不再单独发布按族的服务。
            info!("StoragePlugin call-event sinks published");

            // 唯一的写口：所有族的构造器都经过它落库。EventLog 是它的低层形态
            // （现成的信封直接追加），EventStore 是高层形态（载荷枚举 → 信封）。
            let event_log_store = std::sync::Arc::new(
                crate::postgres::event_log::EventLogStore::new(pool.clone(), deployment.clone())
                    // 写一条要多久：`append_pressure` 判词的写入面读数就从这里来。
                    .with_metrics(Some(metrics_backend.clone()))
                    .with_cold_slot(std::sync::Arc::clone(&event_log_cold_slot)),
            );
            let fact_stream: std::sync::Arc<dyn cog_core::FactStream> = event_log_store.clone();
            let event_log: std::sync::Arc<dyn cog_core::EventLog> = event_log_store.clone();
            let event_store: std::sync::Arc<dyn cog_core::EventStore> = event_log_store;
            ctx.publish_service::<dyn cog_core::FactStream>(fact_stream);
            ctx.publish_service::<dyn cog_core::EventLog>(event_log);
            ctx.publish_service::<dyn cog_core::EventStore>(event_store.clone());
            // 落地事实的读口：与写口同一个库、同一条流。落地通道（cog-github）
            // 不依赖存储层，由装配处把这一份接给它。
            ctx.publish_service::<dyn cog_core::LandingFactReader>(std::sync::Arc::new(
                crate::postgres::landing_states::PostgresLandingFacts::new(pool.clone()),
            ));
            ctx.publish_service::<dyn cog_core::contract::event_doc_sync::DesignDocStatusReader>(
                std::sync::Arc::new(
                    crate::postgres::doc_sync_store::PgDesignDocStatusReader::new(pool.clone()),
                ),
            );

            // 意图到达与接手：写面给对话那一屏，读面给把意图变成待办的那条循环。
            let intents = std::sync::Arc::new(
                crate::postgres::intent_events::IntentEventStore::new(pool.clone()),
            );
            ctx.publish_service::<dyn cog_core::IntentReader>(intents);
            info!("StoragePlugin intent event store published");

            // 判据（终态）的修订：写面落一条 `task`／`terminal_revised` 事实，读面
            // 按待办标记取最近一条。Ralph 循环每一轮开始前读它——判据定了之后要换
            // 那一段话，只能从这里换。
            let revisions: std::sync::Arc<
                dyn cog_core::contract::terminal_revision::TerminalRevisions,
            > = std::sync::Arc::new(
                crate::postgres::terminal_revisions::PostgresTerminalRevisions::new(
                    pool.clone(),
                    event_store.clone(),
                ),
            );
            ctx.publish_service::<dyn cog_core::contract::terminal_revision::TerminalRevisions>(
                revisions,
            );

            // 一条待办被定义：与其他族同一条流、同一个信封；写面只有 `EventStore`，
            // 不再单独发布一个按族分的服务。
            info!("StoragePlugin ledger-item definition store published");

            // 员工两条事实与消息一条事实：名册与会话是它们的投影。
            // 员工事实走同一条流与同一个写口；不再单独发布按族的服务。
            // 消息事实走同一条流与同一个写口；不再单独发布按族的服务。
            info!("StoragePlugin employee and message event stores published");
        } else {
            info!("no PostgreSQL pool: the change candidate queue has no writer in this process");
        }

        // Publish the ceiling each pool was actually given, once per pool.
        // The startup log line says the same thing to whoever is watching the
        // process start; this says it to whoever reads the store later, and
        // `source` keeps a lowered ceiling from being read as the server's
        // answer when the server was never asked.
        if let Some((ceiling, source)) = pg_pool_ceiling {
            for pool in ["users", "messages", "config", "explain"] {
                let mut labels = std::collections::HashMap::new();
                labels.insert(crate::LABEL_POOL.to_string(), pool.to_string());
                labels.insert(crate::LABEL_SOURCE.to_string(), source.to_string());
                if let Err(e) = metrics_backend
                    .record_gauge(
                        cog_core::metric_names::PG_POOL_MAX_CONNECTIONS,
                        f64::from(ceiling),
                        labels,
                    )
                    .await
                {
                    warn!("cannot record the PostgreSQL pool ceiling: {}", e);
                }
            }
        }

        // ── CheckpointStore (must happen before explain_pool is moved into ExplainPool) ──
        let snapshot_store: Arc<dyn cog_core::CheckpointStore> = {
            let snapshot_dir = format!("{}/snapshots", raw_logger_config.base_dir);
            match explain_pool {
                Some(ref pool) => {
                    let store = crate::PostgresSnapshotStore::new(pool.clone());
                    match store.init_schema().await {
                        Ok(()) => {
                            info!("PostgresSnapshotStore initialized");
                            Arc::new(store)
                        }
                        Err(e) => {
                            if strict_persistence {
                                return Err(cog_core::SFError::Config(format!(
                                    "PostgresSnapshotStore init_schema failed (strict_persistence=true): {}",
                                    e
                                )));
                            }
                            warn!(
                                "PostgresSnapshotStore init_schema failed: {}. Falling back to file.",
                                e
                            );
                            cog_core::ignore_lost!(tokio::fs::create_dir_all(&snapshot_dir).await);
                            Arc::new(crate::FileSnapshotStore::new(&snapshot_dir))
                        }
                    }
                }
                None => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(
                            "PostgreSQL pool not available for CheckpointStore (strict_persistence=true)"
                                .into(),
                        ));
                    }
                    cog_core::ignore_lost!(tokio::fs::create_dir_all(&snapshot_dir).await);
                    Arc::new(crate::FileSnapshotStore::new(&snapshot_dir))
                }
            }
        };
        ctx.publish_service(snapshot_store);
        info!("StoragePlugin checkpoint store published");

        // ── 审计流（审计 3.5：不可篡改哈希链，文件追加式）──
        let audit_path = format!("{}/audit/audit.jsonl", raw_logger_config.base_dir);
        match crate::audit_stream::FileAuditStream::open(&audit_path).await {
            Ok(stream) => {
                let stream: Arc<dyn cog_core::AuditStream> = Arc::new(stream);
                ctx.publish_service(stream);
                info!(path = %audit_path, "StoragePlugin audit stream published");
            }
            Err(e) => {
                // 链损坏是严重信号：非严格模式降级为无审计并告警，
                // 严格模式直接失败以便人工介入。
                if strict_persistence {
                    return Err(e);
                }
                warn!(error = %e, "audit stream unavailable; audit disabled");
            }
        }

        // ── Taste intent store (judgements submitted from outside the pipeline) ──
        // 一个存储、两个面：接收提交的那一端与把提交变成活的那一端拿到的不是同一个
        // 能力，谁都不该拿到对方的。两个都由持有共用库的这里发布——提交是证据，接
        // 收方自己再存一份就会有两个「提交了什么」的答案。
        if let Some(ref pool) = explain_pool {
            let store = Arc::new(crate::PostgresTasteIntentStore::new(pool.clone()));
            match store.init_schema().await {
                Ok(()) => {
                    let sink: Arc<dyn cog_core::TasteIntentSink> = store.clone();
                    ctx.publish_service(sink);
                    let source: Arc<dyn cog_core::TasteIntentSource> = store;
                    ctx.publish_service(source);
                    info!("StoragePlugin taste intent store published");
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "PostgresTasteIntentStore init_schema failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!(
                        "PostgresTasteIntentStore init_schema failed: {}. Taste submissions have nowhere to land.",
                        e
                    );
                }
            }
        } else {
            if strict_persistence {
                return Err(cog_core::SFError::Config(
                    "PostgreSQL pool not available for the taste intent store (strict_persistence=true)"
                        .into(),
                ));
            }
            warn!("PostgreSQL pool not available for the taste intent store");
        }

        // ── State backend (for supervisor / orchestrator) ──
        let mut state_backend_pg = false;
        let state_backend: Arc<dyn cog_core::StateBackend> = if let Some(ref pool) = config_pool {
            let backend = crate::PostgresStateBackend::new(pool.clone());
            if let Err(e) = backend.init_schema().await {
                if strict_persistence {
                    return Err(cog_core::SFError::Config(format!(
                        "PostgresStateBackend init_schema failed (strict_persistence=true): {}",
                        e
                    )));
                }
                warn!(
                    "PostgresStateBackend init_schema failed: {}. Falling back to memory.",
                    e
                );
                Arc::new(crate::MemoryStateBackend::new())
            } else {
                info!("PostgresStateBackend initialized");
                state_backend_pg = true;
                Arc::new(backend)
            }
        } else {
            if strict_persistence {
                return Err(cog_core::SFError::Config(
                    "PostgreSQL pool not available for StateBackend (strict_persistence=true)"
                        .into(),
                ));
            }
            Arc::new(crate::MemoryStateBackend::new())
        };
        ctx.publish_service(state_backend.clone());
        info!("StoragePlugin state backend published");

        // ── User store + platform identities (account system) ──
        // PG-backed when the pool exists; absent PG the gateway keeps its
        // no-store bootstrap paths (admin password / demo switch).
        if let Some(ref pool) = config_pool {
            let user_store = crate::PostgresUserStore::new(pool.clone());
            match user_store.init_schema().await {
                Ok(()) => {
                    let store = Arc::new(user_store);
                    let as_user_store: Arc<dyn cog_core::UserStore> = store.clone();
                    ctx.publish_service(as_user_store);
                    let as_identity_store: Arc<dyn cog_core::PlatformIdentityStore> = store;
                    ctx.publish_service(as_identity_store);
                    info!("StoragePlugin user store + platform identities published");
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "PostgresUserStore init_schema failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!(
                        "PostgresUserStore init_schema failed: {}. Account system stays in bootstrap mode.",
                        e
                    );
                }
            }
        }

        // ── Notification store（通知的耐久面） ──
        // 生产者与读者分处两个 Pod：写通知的是演化/审批那一侧，读通知的是
        // 服务端列表。进程内的存储只会把行留在写它的那个 Pod 里，读者永远
        // 看不到，重启就没了。落库后这一面才是两边共用的。
        if let Some(ref pool) = config_pool {
            let notification_store = crate::PostgresNotificationStore::new(pool.clone());
            match notification_store.init_schema().await {
                Ok(()) => {
                    // 已读通知过了保留期**只数不删**：一条通知是平台对某个人说过的
                    // 一句话，行是它的唯一一份，按年龄删就是删事实。数出来的那个数
                    // 才是这一趟的产出——它说「该搬了」，说不了「该丢」。搬迁路径
                    // 与观测日志同形：先落一份读得回来的副本，逐字节校验，才允许删。
                    match notification_store
                        .count_read_past_retention(NOTIFICATION_KEEP_DAYS)
                        .await
                    {
                        Ok(due) if due > 0 => info!(
                            due,
                            days = NOTIFICATION_KEEP_DAYS,
                            "read notifications past retention are due for archiving (kept)"
                        ),
                        Ok(_) => {}
                        Err(e) => warn!(error = %e, "notification retention reading failed"),
                    }
                    let store: Arc<dyn cog_core::NotificationStore> = Arc::new(notification_store);
                    ctx.publish_service(store);
                    info!("StoragePlugin notification store published");
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "PostgresNotificationStore init_schema failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!(
                        "PostgresNotificationStore init_schema failed: {}. Notifications stay in-process.",
                        e
                    );
                }
            }
        }

        // ── Promotion ledger（晋级台账：配额/熔断/审计事实源，与 state
        //    backend 同一存储，避免双副本读到不同账本） ──
        let promotion_ledger: Arc<dyn cog_core::PromotionLedger> = if state_backend_pg {
            Arc::new(crate::PostgresStateBackend::new(
                config_pool.as_ref().expect("checked").clone(),
            ))
        } else {
            Arc::new(crate::MemoryStateBackend::new())
        };
        ctx.publish_service(promotion_ledger);
        info!("StoragePlugin promotion ledger published");

        // ── ObservabilityGateway (must happen before explain_pool is moved into ExplainPool) ──
        //
        // 网关自己的 `subscribe_events` 只能把事件流交给订阅方，没有第二条通道
        // 带上「我漏了几条」，所以那一格要后端才写得下——而它就在这个作用域里。
        let lag_metrics: Option<Arc<dyn cog_core::MetricsBackend>> = Some(metrics_backend.clone());
        let observability_gateway: Arc<dyn cog_core::ObservabilityGateway> = match explain_pool {
            Some(ref pool) => {
                let gateway = crate::PostgresObservabilityGateway::new(pool.clone())
                    .with_event_channel_capacity(
                        ctx.config().system.observability_event_channel_capacity,
                    )
                    .with_metrics(lag_metrics.clone())
                    // The overview reports task counts, and the task-state
                    // surface is the thing that has them: hand over the store
                    // this process writes DAG state to, so both the counts and
                    // the tasks they describe come from one place.
                    .with_state_backend(state_backend.clone());
                match gateway.init_schema().await {
                    Ok(()) => {
                        info!("PostgresObservabilityGateway initialized");
                        // 写者装配完成的那一刻宣告自己存在：失败计数平时一条
                        // 都不写，缺了这条 0，「从没失败」与「没接上」在导出
                        // 面上同形。
                        gateway.seed_persist_failure_series().await;
                        Arc::new(gateway)
                    }
                    Err(e) => {
                        if strict_persistence {
                            return Err(cog_core::SFError::Config(format!(
                                "PostgresObservabilityGateway init_schema failed (strict_persistence=true): {}",
                                e
                            )));
                        }
                        warn!("PostgresObservabilityGateway init_schema failed: {}. Falling back to memory.", e);
                        Arc::new(
                            crate::MemoryObservabilityGateway::new(state_backend.clone())
                                .with_metrics_backend(lag_metrics.clone()),
                        )
                    }
                }
            }
            None => {
                if strict_persistence {
                    return Err(cog_core::SFError::Config(
                        "PostgreSQL pool not available for ObservabilityGateway (strict_persistence=true)"
                            .into(),
                    ));
                }
                Arc::new(
                    crate::MemoryObservabilityGateway::new(state_backend.clone())
                        .with_metrics_backend(lag_metrics.clone()),
                )
            }
        };
        ctx.publish_service(observability_gateway);
        info!("StoragePlugin observability gateway published");

        // What each pool is carrying, rendered on every scrape. The ceiling
        // each one was given is written once to the metric store above; the
        // load on it is a live fact about this process and is published from
        // here, so a pool that has stopped answering the store still reports
        // its own load.
        let pool_readings: Vec<(&'static str, sqlx::PgPool)> = crate::pool_readings::POOL_ROLES
            .iter()
            .zip([
                users_pool.as_ref(),
                messages_pool.as_ref(),
                config_pool.as_ref(),
                explain_pool.as_ref(),
            ])
            .filter_map(|(role, pool)| pool.map(|pool| (*role, pool.clone())))
            .collect();
        ctx.publish_observable(Arc::new(crate::pool_readings::PoolReadings::new(
            pool_readings,
        )));

        ctx.publish(Arc::new(UsersPool(users_pool)));
        ctx.publish(Arc::new(MessagesPool(messages_pool)));
        ctx.publish(Arc::new(ConfigPool(config_pool.clone())));
        ctx.publish(Arc::new(ExplainPool(explain_pool)));
        info!("StoragePlugin PostgreSQL pools published");

        // ── Vector backend ──
        let vector_backend: Arc<dyn cog_core::VectorBackend> =
            if let Ok(qdrant_url) = std::env::var("QDRANT_URL") {
                match crate::QdrantVectorBackend::try_new(&qdrant_url).await {
                    Ok(backend) => {
                        info!("QdrantVectorBackend connected");
                        Arc::new(backend)
                    }
                    Err(e) => {
                        if strict_persistence {
                            return Err(cog_core::SFError::Config(format!(
                            "QdrantVectorBackend connection failed (strict_persistence=true): {}",
                            e
                        )));
                        }
                        warn!(
                            "QdrantVectorBackend connection failed: {}. Falling back to memory.",
                            e
                        );
                        Arc::new(crate::MemoryVectorBackend::new())
                    }
                }
            } else {
                if strict_persistence {
                    return Err(cog_core::SFError::Config(
                        "QDRANT_URL not configured (strict_persistence=true)".into(),
                    ));
                }
                Arc::new(crate::MemoryVectorBackend::new())
            };
        ctx.publish_service(vector_backend);
        info!("StoragePlugin vector backend published");

        // ── Redis client ──
        let redis_endpoint = crate::redis::endpoint::Endpoint::from_env(&redis_url);
        let redis_client = redis_endpoint
            .client()
            .await
            .map_err(|e| cog_core::SFError::Config(format!("Redis client open failed: {}", e)))?;
        let redis_conn = crate::redis::RedisConnection::from_url_with_budget(
            &redis_url,
            crate::redis::RedisConnectBudget::from_env(),
        );
        // Prove the endpoint is reachable at startup; later calls keep using
        // the reconnectable connection so a sentinel failover can redirect them.
        let mut redis_probe = redis_conn.clone();
        redis::cmd("PING")
            .query_async::<String>(&mut redis_probe)
            .await
            .map_err(|e| cog_core::SFError::Config(format!("Redis connection failed: {}", e)))?;
        info!("Redis connection established");
        ctx.publish(Arc::new(RedisClient(redis_client)));

        // The key-value contract, over the same shared connection the rest of
        // this crate's backends use. Published as a service rather than handing
        // consumers this crate's driver handle: a session manager or a quota
        // counter needs the operations, not the driver, and a consumer that
        // links the driver is a consumer that rebuilds whenever the driver
        // moves. The driver handle above stays published for the callers that
        // genuinely need to open their own connection.
        // Re-resolving per attempt: when sentinels are configured the store
        // follows the master they name after a failover, instead of retrying
        // the host that was master when this process started.
        let key_value_store: Arc<dyn cog_core::KeyValueStore> = Arc::new(
            crate::RedisKeyValueStore::on_demand_with_budget(
                &redis_url,
                cog_core::config::RedisConnectBudget::from_env(),
            )
            .map_err(|e| cog_core::SFError::Config(format!("Redis key-value store failed: {e}")))?,
        );
        ctx.publish_service(key_value_store);
        info!("StoragePlugin key-value store published");

        // ── Dead-letter queue (Redis) ──
        //
        // The executor moves a task here after `fail_task` reports that it can
        // never succeed; with no queue on the other end that move is a return
        // value nobody acts on and the task is dropped with nothing recording
        // it. Published rather than built by the orchestrator because the
        // concrete backend lives in this crate: the orchestrator speaks the
        // `DeadLetterQueue` trait from `cog-core` and consumes the service, the
        // same shape as the state backend, raw logger and object backend above.
        // It reuses the connection opened just above -- one process keeps one
        // shared Redis manager, not one per backend.
        let dead_letter_queue: Arc<dyn cog_core::DeadLetterQueue> =
            Arc::new(crate::RedisDeadLetterQueue::from_connection(
                redis_conn.clone(),
                format!("orchestrator:dlq:{dag_workspace_id}"),
            ));
        ctx.publish_service(dead_letter_queue);
        info!("StoragePlugin dead-letter queue published");

        // ── Agent WAL (Redis) ──
        //
        // The agent's durable event log, read back by `replay_events` after a
        // checkpoint restore. With no production caller of `Agent::with_wal`
        // every agent ran `wal: None`, so the checkpoint's `event_offset` was
        // always 0 and the replay silently restored nothing -- the snapshot and
        // the events after it came apart, which is the one thing the WAL is
        // there to prevent. Published from here for the same reason as the
        // dead-letter queue: the concrete backend lives in this crate and the
        // consumer speaks the `WalBackend` trait from `cog-core`. It shares the
        // connection opened above, like the queue and the registry below.
        // The cap is the store's only bound on an agent's log: the key is
        // appended to for the agent's whole life and nothing deletes it. The
        // number and the trade it makes are stated on the constant.
        let wal_redis = Arc::new(
            crate::wal::RedisWalBackend::from_connection(redis_conn.clone())
                .with_max_entries(crate::wal::WAL_MAX_ENTRIES_PER_SESSION),
        );
        // The cap in the write path only reaches a log that is written again.
        // A session that ended while over it never appends, so its whole log
        // stays in the store for as long as the key does -- the sweep is what
        // applies the same bound to that population.
        let wal_shutdown = ctx
            .consume::<cog_core::ShutdownSignal>()
            .map(|s| (*s).clone())
            .unwrap_or_default();
        let _wal_sweep = Arc::clone(&wal_redis).spawn(wal_shutdown.clone());
        // The cap bounds a live log; nothing bounded the store. Every retired
        // agent left its log behind and every finished squad left one per
        // member, so the store grew with the number of sessions ever run
        // rather than with the number alive. The retirement pass is what gives
        // that memory back; it removes a log only when its session is gone from
        // the registry and the log has not grown in a full pass, so a log
        // anyone can still append to is never touched.
        let _wal_retirement = Arc::clone(&wal_redis).spawn_retirement(wal_shutdown);
        let wal_backend: Arc<dyn cog_core::WalBackend> = wal_redis;
        ctx.publish_service(wal_backend);
        info!("StoragePlugin WAL backend published");

        // ── AgentRegistry (Redis) ──
        let mut agent_registry = crate::RedisAgentRegistry::new(redis_conn.clone())
            .with_ttl_seconds(ctx.config().agent.registration_ttl_secs);
        // 发号与离场的事件写者：有 PG 就让注册表自己写，没有就只写名册。
        if let Some(pool) = self.pg_pool.clone() {
            let store: std::sync::Arc<dyn cog_core::EventStore> = std::sync::Arc::new(
                crate::postgres::event_log::EventLogStore::new(pool.clone(), deployment_name()),
            );
            let keys = std::sync::Arc::new(crate::postgres::key_events::KeyEventStore::new(
                pool.clone(),
                store.clone(),
            ));
            ctx.publish_service::<dyn cog_core::SecurityKeys>(keys);
            agent_registry = agent_registry.with_events(store);
        }
        let agent_registry_dyn: Arc<dyn cog_core::AgentRegistry> = Arc::new(agent_registry);
        ctx.publish_service(agent_registry_dyn);
        info!("StoragePlugin agent registry published");

        // ── Inbox stream retirement ──
        //
        // Every agent gets `orchestrator:agent:{id}:inbox` and nothing removed
        // it when the agent did, so the store grew with the number of instances
        // ever started. The pass shares this process's one Redis manager and
        // asks the same question the log retirement asks -- is the name still in
        // the registry -- because an empty stream with no owner is the only
        // shape that can be removed without destroying a command somebody was
        // told had been delivered.
        let inbox_retirement = Arc::new(crate::inbox_retirement::InboxRetirement::new(
            redis_conn.clone(),
        ));
        // What the pass refuses to remove is a reading too, and it is the half
        // nobody had: an inbox whose agent is gone but which still holds entries
        // is never delivered, never retired and — before this — never counted.
        ctx.publish_observable(inbox_retirement.readings());
        let _inbox_retirement = inbox_retirement.spawn_retirement(
            ctx.consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default(),
        );

        // ── HookArchive (PostgreSQL) ──
        if let Some(ref pool) = config_pool {
            let archive = crate::PostgresHookArchive::new(pool.clone());
            match archive.init_schema().await {
                Ok(()) => {
                    info!("PostgresHookArchive initialized");
                    let archive_dyn: Arc<dyn cog_core::HookArchive> = Arc::new(archive);
                    ctx.publish_service(archive_dyn);
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "PostgresHookArchive init_schema failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!(
                        "PostgresHookArchive init_schema failed: {}. Archive disabled.",
                        e
                    );
                }
            }
        }

        // ── Project audit log (PostgreSQL) ──
        //
        // 项目面的写操作要把「谁、何时、改前改后」落成可查的一行。`audit_logs`
        // 这张表从建起来就有分区与索引，一直没有写者；这里给它一个。发布成服务而不是
        // 塞进网关卡，是因为库只在这一个插件的进程里连着。
        if let Some(ref pool) = config_pool {
            let audit = crate::postgres::PgProjectAuditLog::new(pool.clone());
            // 建不出索引不等于用不了：表本身是迁移建的，索引只决定查询快慢。
            // 所以失败只记一条日志，写者照发——不发的话审计整片消失，而它消失的
            // 样子（每次写都记成 unwired）比缺一条索引难查得多。
            if let Err(e) = audit.init_schema().await {
                warn!("ProjectAuditLog init_schema failed, index missing: {e}");
            }
            let audit: Arc<dyn crate::postgres::ProjectAuditLog> = Arc::new(audit);
            ctx.publish_service(audit);
            info!("ProjectAuditLog published");
        }

        // ── Media backend (LiveKit) ──
        {
            let media_config = &ctx.config().providers.media;
            if media_config.enabled {
                let provider = media_config.provider.as_str();
                #[cfg(feature = "livekit")]
                if provider == "livekit" {
                    let api_key = std::env::var("LIVEKIT_API_KEY")
                        .ok()
                        .or_else(|| {
                            media_config
                                .options
                                .get("api_key")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_default();
                    let api_secret = std::env::var("LIVEKIT_API_SECRET")
                        .ok()
                        .or_else(|| {
                            media_config
                                .options
                                .get("api_secret")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_default();
                    let server_url = std::env::var("LIVEKIT_SERVER_URL")
                        .ok()
                        .or_else(|| {
                            media_config
                                .options
                                .get("server_url")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_default();
                    if api_key.is_empty() || api_secret.is_empty() || server_url.is_empty() {
                        warn!("LiveKit media backend enabled but missing api_key, api_secret, or server_url");
                    } else {
                        let backend =
                            crate::LiveKitMediaBackend::new(cog_core::MediaBackendConfig {
                                api_key,
                                api_secret,
                                server_url,
                            });
                        info!("LiveKit media backend initialized");
                        let backend_dyn: Arc<dyn cog_core::MediaBackend> = Arc::new(backend);
                        ctx.publish_service(backend_dyn);
                    }
                }
                #[cfg(not(feature = "livekit"))]
                if provider == "livekit" {
                    warn!("LiveKit media backend requested but crate compiled without livekit feature");
                } else {
                    warn!(
                        "Unknown media provider: {}. Media backend disabled.",
                        provider
                    );
                }
            }
        }

        // ── RawLogger ──
        let raw_logger: Arc<dyn cog_core::RawLogger> = if !raw_logger_config.enabled {
            info!("Raw logger disabled (NoopRawLogger)");
            Arc::new(crate::NoopRawLogger::new())
        } else {
            let logger_config = cog_core::raw_logger::RawLoggerConfig {
                enabled: true,
                base_dir: raw_logger_config.base_dir.clone(),
                max_buffer_size: raw_logger_config.max_buffer_size,
                format: raw_logger_config.format,
                zstd_level: raw_logger_config.zstd_level,
                flush_interval_secs: raw_logger_config.flush_interval_secs,
            };
            // 生效值先报出来。这条配置有不止一个来源（配置文件与 env 覆盖），
            // 光看哪一层写了什么推不出最后用的是哪份；能读的只有这里。
            info!(
                "Raw logger configured: base_dir={} format={:?} max_buffer_size={} flush_interval_secs={}",
                logger_config.base_dir,
                logger_config.format,
                logger_config.max_buffer_size,
                logger_config.flush_interval_secs
            );
            // The wire format is the protocol crate's business: the assembly
            // publishes the codec and this plugin consumes it, so no concrete
            // codec is named here. A codec that was never published is the same
            // failure as one that could not be built — the logger still cannot
            // be created, and the branch below says so out loud.
            let built = match ctx.consume_service::<dyn cog_core::RawRecordCodec>() {
                Some(codec) => crate::FileRawLogger::new(logger_config, codec).await,
                None => Err(cog_core::SFError::Config(
                    "raw logging is enabled but the assembly published no RawRecordCodec".into(),
                )),
            };
            match built {
                Ok(logger) => {
                    info!("FileRawLogger enabled");
                    Arc::new(logger)
                }
                // 退回 Noop 会让进程照常跑、日志静默断流，事后翻目录才发现少了
                // 东西。严格要求持久化时直接拒绝启动，否则至少要把"现在没有
                // raw 日志"连同生效目录一起说出来，而不是留个无声的兜底。
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "raw logging is enabled but the logger could not be created (strict_persistence=true): {e}"
                        )));
                    }
                    warn!(
                        "Raw logging is enabled but the logger could not be created: {}. \
                         Raw records and the log-based replay path are OFF; nothing will be written under {}.",
                        e, raw_logger_config.base_dir
                    );
                    Arc::new(crate::NoopRawLogger::new())
                }
            }
        };
        ctx.publish_service(raw_logger);
        info!("StoragePlugin raw logger published");

        // ── TraceStore ──
        let trace_store: Arc<dyn cog_core::TraceStore> =
            match std::env::var("COGNEVA_TRACE_STORE_BACKEND").as_deref() {
                Ok("redis") => match crate::RedisBackend::new(&redis_url).await {
                    Ok(backend) => {
                        info!("RedisTraceStore initialized (hot tier)");
                        Arc::new(crate::RedisTraceStore::new(backend, None))
                    }
                    Err(e) => {
                        warn!(
                            "Failed to create RedisTraceStore: {}. Falling back to FileTraceStore.",
                            e
                        );
                        let trace_dir = format!("{}/traces", raw_logger_config.base_dir);
                        cog_core::ignore_lost!(tokio::fs::create_dir_all(&trace_dir).await);
                        Arc::new(crate::FileTraceStore::new(&trace_dir))
                    }
                },
                Ok("s3") => {
                    warn!(
                        "S3TraceStore requires S3 configuration. Falling back to FileTraceStore."
                    );
                    let trace_dir = format!("{}/traces", raw_logger_config.base_dir);
                    cog_core::ignore_lost!(tokio::fs::create_dir_all(&trace_dir).await);
                    Arc::new(crate::FileTraceStore::new(&trace_dir))
                }
                _ => {
                    let trace_dir = format!("{}/traces", raw_logger_config.base_dir);
                    if let Err(e) = tokio::fs::create_dir_all(&trace_dir).await {
                        warn!("Failed to create trace dir {}: {}", trace_dir, e);
                    }
                    info!("FileTraceStore initialized at {}", trace_dir);
                    Arc::new(crate::FileTraceStore::new(&trace_dir))
                }
            };
        ctx.publish_service(trace_store);
        info!("StoragePlugin trace store published");

        // ── RawLogIndexStore ──
        // The index locates raw files for replay; losing it on restart means
        // the files are still there but nothing can find them, so the
        // in-memory store is only acceptable when persistence is not required.
        let raw_log_index_store: Arc<dyn cog_core::RawLogIndexStore> = match self.pg_pool.clone() {
            Some(pool) => {
                info!("PostgresRawLogIndexStore initialized");
                Arc::new(crate::PostgresRawLogIndexStore::new(pool))
            }
            None => {
                if strict_persistence {
                    return Err(cog_core::SFError::Config(
                        "No PostgreSQL pool for RawLogIndexStore (strict_persistence=true)".into(),
                    ));
                }
                warn!("No PostgreSQL pool; raw log index will not survive a restart");
                Arc::new(crate::MemoryRawLogIndexStore::new())
            }
        };
        ctx.publish_service(raw_log_index_store);
        info!("StoragePlugin raw log index store published");

        // ── ChangeLedgerStore ──
        // The ledger *is* the account, not a cache of one: its rows are the only
        // place the outstanding set exists, and the repository copy is rendered
        // from them. There is no in-memory fallback for the same reason there is
        // no fallback for the account itself -- a process-local ledger would
        // report its own state as the platform's, which is the failure this
        // table was built to remove. Without a pool nothing is published, and
        // the loop that maintains it finds no store and leaves the ledger alone.
        if let Some(pool) = self.pg_pool.clone() {
            let events: Arc<dyn cog_core::EventStore> = Arc::new(
                crate::postgres::event_log::EventLogStore::new(pool.clone(), deployment_name()),
            );
            let store: Arc<dyn cog_core::ChangeLedgerStore> =
                Arc::new(crate::PostgresChangeLedgerStore::new(pool).with_events(events));
            ctx.publish_service(store);
            info!("StoragePlugin change ledger store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for ChangeLedgerStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; the change ledger is unavailable in this deployment");
        }

        // ── RoundEvents ──
        // 定批的落点：这一轮做哪几条，钉进事件流。与账本同池、同一条链：账本说
        // 「欠着什么」，这一族说「这一轮做的是哪几条」。没有池就不发布，循环按
        // 「没有可钉住的地方」跑——那一句在它启动时说得清，而不是让每一拍悄悄退回
        // 「没有钉住」。
        if let Some(pool) = self.pg_pool.clone() {
            let deployment = std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV)
                .unwrap_or_else(|_| "cogneva".to_string());
            let store: Arc<dyn cog_core::RoundEvents> =
                Arc::new(crate::RoundEventStore::new(pool, deployment));
            ctx.publish_service(store);
            info!("StoragePlugin round events published");
        }

        // ── PrincipleLedgerStore ──
        // The same shape and the same reason as the change ledger above: the
        // account is the table, a process-local one would report its own state
        // as the platform's, and without a pool nothing is published and the
        // loop that maintains it leaves the account alone.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::PrincipleLedgerStore> =
                Arc::new(crate::PostgresPrincipleLedgerStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin principle ledger store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for PrincipleLedgerStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; the principle ledger is unavailable in this deployment");
        }

        // ── RuntimePrincipleStore ──
        // The rules in force are the platform's, not this pod's. Published only
        // with a pool, for the same reason as the ledgers above: a process-local
        // copy would tell one pod's employees a different set of rules than the
        // next pod's, and the difference would look like a rule that comes and
        // goes. Without a pool runs carry only their base instruction.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::RuntimePrincipleStore> =
                Arc::new(crate::PostgresRuntimePrincipleStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin runtime principle store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for RuntimePrincipleStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; runtime principles are unavailable in this deployment");
        }

        // ── ResourceEventStore ──
        // The fourth account, and the same rule for the same reason: the table
        // is where an event outlives the process that saw it, and a
        // process-local one would lose every refusal with the pod that counted
        // it -- which is the state this account was built to leave. Without a
        // pool nothing is published, and the loop that carries the events finds
        // no store and stays away.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::ResourceEventStore> =
                Arc::new(crate::PostgresResourceEventStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin resource event store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for ResourceEventStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; the resource account is unavailable in this deployment");
        }

        // ── BackupRunStore ──
        // The backup account is the table, the same as the two ledgers above, and
        // the same rule applies for the same reason: without a pool nothing is
        // published and the loop that reads it stays away. There is no in-memory
        // fallback, and here that matters more than for the ledgers -- the rows
        // are written by a *different process* on a schedule, so a
        // process-local account would not merely report its own state as the
        // platform's, it would report nothing at all and look empty.
        //
        // The writers do not come through here. Each backup run holds its own
        // connection and writes its own row; this publication is the read side,
        // which is the half that has to be resident to be worth anything.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::BackupRunStore> =
                Arc::new(crate::PostgresBackupRunStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin backup run store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for BackupRunStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; the backup account is unavailable in this deployment");
        }

        // ── DecisionStatsStore ──
        // The decision counters are the meta-learning engine's evidence, and the
        // engine lives in another process than the one that reads them. A table
        // is where two writers' increments add up instead of overwriting each
        // other, and where the evidence survives a pod that is replaced -- which
        // is the ordinary life of an evolution deployment.
        //
        // Unlike the accounts above, a missing pool is not a startup failure in
        // strict mode: the engine keeps a snapshot on its own volume, and a
        // deployment without a database can still learn, just without the
        // concurrency the table buys. Refusing to start over that would trade a
        // working single-writer engine for none.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::DecisionStatsStore> =
                Arc::new(crate::PostgresDecisionStatsStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin decision stats store published");
        } else {
            warn!("No PostgreSQL pool; decision counters stay in the engine's own snapshot");
        }

        // ── PgeStageStore ──
        // A pass writes its plan, its diff and its verdict here as each is
        // produced. They used to live in the pipeline's local variables, so a
        // run that stopped between two calls — an upstream quota running out is
        // the observed case — lost everything it had already paid for and the
        // next pass bought it again. The table is the same database the change
        // ledger lives in, so one join answers "what did this change's run
        // produce"; nothing is derived from the pod's own disk, which is where
        // the previous attempt at this kept it and why it did not survive a
        // reschedule.
        if let Some(pool) = self.pg_pool.clone() {
            let store = crate::PostgresPgeStageStore::new(pool);
            match store.init_schema().await {
                Ok(()) => {
                    let store: Arc<dyn cog_core::PgeStageStore> = Arc::new(store);
                    ctx.publish_service(store);
                    info!("StoragePlugin PGE stage-product store published");
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "PostgresPgeStageStore init_schema failed (strict_persistence=true): {e}"
                        )));
                    }
                    warn!(
                        "PostgresPgeStageStore init_schema failed: {e}. PGE runs will not be \
                         re-enterable and their stage products live only as long as the process."
                    );
                }
            }
        } else {
            warn!(
                "No PostgreSQL pool; PGE stage products are not stored and a run that dies \
                 halfway has to buy its plan, diff and verdict again"
            );
        }

        // ── GovernanceStore ──
        // Faces and their readings are task-graph rows, not a second account.
        // The store is published only where the task table lives, for the same
        // reason the ledgers are: a process-local copy would answer "who owns
        // this face" from its own memory while the work it is describing runs
        // against the shared table.
        if let Some(pool) = self.pg_pool.clone() {
            let store: Arc<dyn cog_core::GovernanceStore> =
                Arc::new(crate::PostgresGovernanceStore::new(pool));
            ctx.publish_service(store);
            info!("StoragePlugin governance store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for GovernanceStore (strict_persistence=true)".into(),
            ));
        } else {
            warn!("No PostgreSQL pool; face ownership and drift are unavailable");
        }

        // ── ObjectBackend (singleton for all modules) ──
        let http_client = ctx.consume_service::<dyn cog_core::HttpClient>();
        let object_backend =
            build_object_backend(&storage_provider_config, &data_dir, http_client)?;
        // 桶在不在，启动时问一次：引用能不能取回全文取决于它。这里不拦启动——
        // 对象存储短暂不可用不该让整个网关起不来——但失败要足以被看见：一行
        // error 点名桶，读的人知道这一刻外置正文的引用不可解。
        if let Err(error) = object_backend.ensure_ready().await {
            tracing::error!(
                error = %error,
                provider = %storage_provider_config.provider,
                "对象存储没有准备好：外置正文的引用此刻不可解"
            );
        }
        info!(
            "StoragePlugin object backend published (provider={})",
            storage_provider_config.provider
        );
        // 对象后端此刻才建好：把归档冷段接给事件流读面，旧游标跨归档月份续读。
        let _ = event_log_cold_slot.set(crate::postgres::event_log::ColdFacts::new(
            object_backend.clone(),
        ));
        ctx.publish_service(object_backend.clone());

        // ── 切换后端时，本地那份对象还在不在 ──
        // 从 `local-fs` 换到对象存储是一次数据搬迁，不是一次配置改动：新后端
        // 看不到旧后端写在盘上的对象，而这件事在切换后没有任何报错——读到的
        // 就是「空库」。启动时数一次、放在日志里，切换当天就能看见搬没搬完；
        // 「数到 0」与「没数成」分开写，后者不许读成前者。
        if let Some(base) =
            crate::backends::object_backends::local_object_base(&storage_provider_config)
        {
            let path = base.display().to_string();
            let objects = match crate::backends::object_backends::objects_on_disk(&base).await {
                Ok(0) => {
                    info!(
                        path = %path,
                        "object store is not local-fs and the local object tree is empty; nothing was left behind"
                    );
                    Some(0)
                }
                Ok(objects) => {
                    warn!(
                        path = %path,
                        objects,
                        "object store is not local-fs but this path still holds objects written while it was; they are not visible through the active backend until they are copied into it"
                    );
                    Some(objects)
                }
                Err(e) => {
                    warn!(
                        path = %path,
                        error = %e,
                        "object store is not local-fs; the local object tree could not be read, so how many objects it still holds is unknown — not zero"
                    );
                    None
                }
            };
            // 同一件事也要从抓取面答一次：看着日志的人当场就知道，而看告警的人
            // 只问得到序列。两者读的是同一次清点，不各数一遍。
            crate::legacy_object_tree::record_scan(crate::legacy_object_tree::LegacyObjectTree {
                provider: storage_provider_config.provider.clone(),
                path,
                objects,
            });
        }
        ctx.publish_observable(std::sync::Arc::new(
            crate::legacy_object_tree::LegacyObjectTreeObservable,
        ));

        // ── 数据库健康 ──
        // 报健康的进程（网关）不持有连接池：池是这一侧的资产。这里给出一个只回答
        // 「还答不答」的入口，探针按 `cog_core::DatabaseHealth` 问。
        if let Some(pool) = self.pg_pool.clone() {
            let health: Arc<dyn cog_core::DatabaseHealth> =
                Arc::new(crate::postgres::PgDatabaseHealth::new(pool));
            ctx.publish_service(health);
        }

        // ── Conversations and datasets ──
        // 三样东西同一个形状：网关要写要读、SQL 在本 crate、库只在这个进程里连。
        // 一律发布成服务，调用方按 `cog_core` 的契约问——否则每个想读一句对话的
        // 进程都得为了两张表认识这个 crate 的池与实现。
        if let Some(pool) = self.pg_pool.clone() {
            let turns: Arc<dyn cog_core::ChatTurnStore> =
                Arc::new(crate::PostgresChatTurnStore::new(pool.clone()));
            ctx.publish_service(turns);
            let conversation: Arc<dyn cog_core::AgentMessageStore> =
                Arc::new(crate::PostgresAgentMessageStore::new(pool.clone()));
            ctx.publish_service(conversation);
            let catalog: Arc<dyn crate::postgres::DatasetCatalog> =
                Arc::new(crate::PostgresDatasetCatalog::new(pool));
            let datasets: Arc<dyn cog_core::DatasetStore> =
                Arc::new(crate::ObjectDatasetStore::new(object_backend, catalog));
            ctx.publish_service(datasets);
            info!("StoragePlugin chat transcript, agent conversation and dataset store published");
        } else if strict_persistence {
            return Err(cog_core::SFError::Config(
                "No PostgreSQL pool for chat transcripts, agent conversations or datasets \
                 (strict_persistence=true)"
                    .into(),
            ));
        } else {
            warn!(
                "No PostgreSQL pool; chat transcripts, agent conversations and datasets are \
                 unavailable"
            );
        }

        // ── Roles contended over the shared database ──
        // The loops that must happen once per deployment rather than once per
        // replica take a lease here, on the database they already share. A
        // deployment that reaches this point has a pool, so its replicas can
        // arbitrate; one that does not never gets here, and its loops run
        // unarbitrated exactly as they did before there were leases — which is
        // the right answer for a deployment whose single replica holds all the
        // state in question on its own volume.
        //
        // Published here rather than in `start`, because the loops that contend for
        // these roles are not all in this plugin and the phases do not overlap:
        // every plugin's `init` runs before any plugin's `start`, while the
        // `start`s run in parallel with each other.
        let lease_broker: Option<Arc<dyn cog_core::OwnerLeaseBroker>> = match self.pg_pool.clone() {
            Some(pool) => match crate::PgOwnerLeaseBroker::new(pool).await {
                Ok(broker) => {
                    match broker.holders().await {
                        Ok(held) if !held.is_empty() => info!(
                            holder = broker.holder(),
                            roles = ?held,
                            "owner-lease broker ready; roles held as of this process starting"
                        ),
                        Ok(_) => info!(
                            holder = broker.holder(),
                            "owner-lease broker ready; no role is held yet"
                        ),
                        // Not fatal: the row is readable in the database by
                        // anyone who wants it, and failing to read it here
                        // says nothing about being able to take a lease.
                        Err(e) => warn!(
                            holder = broker.holder(),
                            error = %e,
                            "owner-lease broker ready but the held roles could not be listed"
                        ),
                    }
                    let broker: Arc<dyn cog_core::OwnerLeaseBroker> = Arc::new(broker);
                    ctx.publish_service(broker.clone());
                    Some(broker)
                }
                Err(e) => {
                    // The loops go on unarbitrated, which is the right
                    // answer for one replica and the wrong one for two. That
                    // is a state the deployment decides, and this line is
                    // the only place it becomes visible.
                    warn!(
                        error = %e,
                        "owner-lease broker could not be created; single-writer loops in \
                         this process will run without arbitration"
                    );
                    None
                }
            },
            None => None,
        };

        self.lease_broker = lease_broker;

        // The observability-event capacity loop's reading face: the target
        // each beat computed, the unit it is in, whether its input was
        // measured, and how many beats it has run. Published here rather than
        // where the loop starts, because the scrape snapshot is taken during
        // `init` -- a face published after it is live on the loop and absent
        // from every scrape.
        let retention_readings = Arc::new(cog_core::retention::RetentionReadings::new());
        ctx.publish_observable(retention_readings.clone());
        self.retention_readings = Some(retention_readings);

        self.initialized = true;
        Ok(())
    }

    async fn start(&self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        // ── Roles contended over the shared database ──
        // Built and published in `init`, and read back from there rather than
        // built again: the loops in this plugin and the ones in other plugins
        // contend over the same rows, and a second broker here would be a second
        // answer to one question.
        let lease_broker = self.lease_broker.clone();

        // Evolution replicas may run as hold/wait under a Postgres advisory
        // lock; other processes leave the environment unset and are unchanged.
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone());
            crate::postgres::evolution_lease::hold_if_configured(&pool, shutdown).await?;
        }

        // ── Attempt journal: every attempt's conversation, in order ──
        // 内核写它（每次模型说话之前、每次工具返回之后），续跑读它。装成进程
        // 级单例而不是一路传进去：内核不认识数据库，而这条依赖不该为了一个
        // 辅助设施掉转方向。
        //
        // 建表失败只告警、不拦启动：续跑是省钱的辅助，为它让整个进程起不来是
        // 拿辅助换主线。代价是这一段没有断点，而那条事实出现在启动日志里。
        if let Some(pool) = self.pg_pool.clone() {
            let journal = Arc::new(crate::PostgresAttemptJournal::new(pool));
            match journal.init_schema().await {
                Ok(()) => {
                    let keep = crate::postgres::attempt_journal_store::keep_days_from_env();
                    let shutdown = ctx
                        .consume::<cog_core::ShutdownSignal>()
                        .map(|s| (*s).clone())
                       .unwrap_or_default();
                    cog_core::attempt_journal::install(journal.clone());
                    drop(crate::postgres::attempt_journal_store::spawn_sweeper(
                        journal,
                        keep.saturating_mul(86_400),
                        shutdown,
                    ));
                    info!(
                        keep_days = keep,
                        "attempt journal installed; an interrupted attempt resumes from its last \
                         recorded step, and closed journals past the window are counted rather \
                         than deleted"
                    );
                }
                Err(e) => warn!(
                    "the attempt journal table could not be created: {}. Interrupted attempts will restart from the beginning.",
                    e
                ),
            }
        }

        // ── Tier migrator (raw-log cold-tier migration) ──
        if ctx.config().tier_migrator.enabled {
            if let Some(store) = ctx.consume_service::<dyn cog_core::RawLogIndexStore>() {
                // Reuse the published singleton. Building a second local-fs
                // backend here put cold objects on the pod's own disk, so a
                // reader on another replica could not find what this wrote.
                let object_backend = ctx.consume_service::<dyn cog_core::ObjectBackend>();
                let base_dir = ctx.config().raw_logger.base_dir.clone();
                let cold_dir = format!("{}/cold", base_dir);
                let tier_config = ctx.config().tier_migrator.clone();
                let metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
                let shutdown = ctx
                    .consume::<cog_core::ShutdownSignal>()
                    .map(|s| (*s).clone())
                    .unwrap_or_default();
                match object_backend {
                    Some(object_backend) => {
                        let role = lease_broker.clone();
                        tokio::spawn(async move {
                            let mut migrator = crate::TierMigrator::new(
                                base_dir,
                                crate::tier_policy_from_config(&tier_config),
                                object_backend,
                                store,
                            );
                            if let Some(mb) = metrics {
                                migrator = migrator.with_metrics(mb);
                            }
                            if let Some(broker) = role {
                                migrator = migrator.with_role(broker);
                            }
                            let _handle = Arc::new(migrator).spawn(shutdown);
                            info!("TierMigrator started");
                        });
                    }
                    None => {
                        warn!(
                            "TierMigrator enabled but no ObjectBackend published; cold tier will not migrate"
                        );
                    }
                }
                // The local cold dir only exists for readers that resolve a
                // `file://` cold path without the object backend's help.
                if let Err(e) = tokio::fs::create_dir_all(&cold_dir).await {
                    warn!("Failed to create cold-tier dir {}: {}", cold_dir, e);
                }
            }
        } else {
            info!("TierMigrator disabled");
        }

        // ── Partition maintenance ──
        // Without a live window the time-series tables reject writes: their key
        // has no partition to route to. Keep it open and alert on backlog.
        if let Some(pool) = self.pg_pool.clone() {
            let interval_secs = ctx.config().system.partition_maintenance_interval_secs;
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let pm_metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
            if pm_metrics.is_none() {
                warn!(
                    "MetricsBackend not published; partition maintenance outcomes will not be reported"
                );
            }
            let maintainer = std::sync::Arc::new(
                crate::PartitionMaintainer::new(
                    pool,
                    crate::partition_maintainer::time_series_tables(),
                )
                .with_metrics(pm_metrics),
            );
            drop(maintainer.spawn(interval_secs, shutdown));
            info!("PartitionMaintainer started");
        } else {
            info!("PartitionMaintainer disabled (no PostgreSQL pool)");
        }

        // ── Metrics sample log capacity and retired-name release ──
        // Only the PostgreSQL sample log grows without bound; the in-memory
        // backend dies with the process. A budget of 0 disables pruning, which
        // is also how a deployment opts out — the sweep is idempotent across
        // processes, but only the deployment that means to hold the log down
        // should be the one doing it, and among the replicas of such a
        // deployment the lease decides which one. The release of retired names
        // is attached to this loop for its cadence, not for its gate: it runs
        // every cycle whether or not anything is being pruned, because whether a
        // retired name is still served is not a capacity decision. Concurrent
        // releases are harmless — every deployment ships the same list and a
        // second one finds the rows already gone.
        let sample_max_rows = ctx.config().metrics.sample_max_rows;
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();

            // Both readings that name a deployment take the name from one place,
            // so "this deployment declared nothing" and "this deployment's passes
            // found nothing" are read against the same subject.
            let deployment = deployment_name();
            let mut retirement = crate::RetirementPass::new(std::sync::Arc::new(
                crate::MetricsRetirement::new(pool.clone()),
            ))
            .with_deployment(deployment.clone());
            if let Some(mb) = metrics.clone() {
                retirement = retirement.with_metrics(mb);
            }

            let mut cap = crate::MetricsSampleLog::new(pool, sample_max_rows)
                .with_retirement(std::sync::Arc::new(retirement))
                .with_deployment(deployment);
            if let Some(mb) = metrics {
                cap = cap.with_metrics(mb);
            }
            let _handle = Arc::new(cap).spawn(shutdown.clone());
            if sample_max_rows == 0 {
                info!("Metrics sample log: no capacity declared (sample_max_rows=0)");
            } else {
                info!(sample_max_rows, "Metrics sample log measuring started");
            }
        } else {
            info!("Metrics sample capacity disabled (no PostgreSQL pool)");
        }

        // ── Observability event log capacity ──
        // Same shape as the sample log above and for the same reason: the
        // table is append-only and, unlike the sample log, nothing removed a
        // row from it at all until this loop existed. It is the largest table
        // the platform owns (2.92 M rows / 1.6 GB on 2026-10-27) and every row
        // travels in the nightly backup whose restore the drill has to finish
        // inside its per-pass budget — so this is the growth that turns a
        // bounded drill into a killed one.
        //
        // The read window is not a second retention knob: it is the floor the
        // capacity may not cross, because the historical-events view asks for
        // the last day and a sweep that deleted inside it would answer a
        // well-formed query with a silent gap.
        // Every retention loop in this process reports through one reading
        // face: the target each beat computed, the unit it is in, whether its
        // input was measured, and how many beats it has run. A target that does
        // not move between beats is correct; the beat count is what separates a
        // steady table from a stopped sweep.
        let retention_readings = self.retention_readings.clone().unwrap_or_default();
        let database_volume = cog_core::retention::database_volume_from_env();
        let event_max_rows = crate::observability_event_cap::max_rows_from_env();
        let event_read_window = crate::observability_event_cap::read_window_from_env();
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let mut cap = crate::EventLogCap::new(pool, event_max_rows)
                .with_read_window(event_read_window)
                .with_database_volume(database_volume)
                .with_readings(retention_readings.clone())
                .with_deployment(deployment_name());
            if let Some(mb) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                cap = cap.with_metrics(mb);
            }
            let _handle = Arc::new(cap).spawn(shutdown.clone());
            if event_max_rows == 0 {
                info!("Observability event capacity disabled (max rows = 0)");
            } else {
                info!(
                    event_max_rows,
                    read_window_secs = event_read_window.as_secs(),
                    "Observability event capacity started"
                );
            }
        } else {
            info!("Observability event capacity disabled (no PostgreSQL pool)");
        }

        // ── Event stream census ──
        // 事件流是账的正本，而「今天一条都没进」与「写入口坏了」在别的读数上同形。
        // 这一格按 kind 数最近一天进了多少行；闭集里的每一条都印，没有行印 0。
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            match ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                Some(mb) => {
                    crate::event_stream_census::spawn(pool, mb, shutdown);
                    info!(
                        window_secs = crate::event_stream_census::WINDOW_SECONDS,
                        "Event stream census started"
                    );
                }
                None => info!("Event stream census disabled (no metrics backend)"),
            }
        } else {
            info!("Event stream census disabled (no PostgreSQL pool)");
        }

        // ── Checkpoint store capacity ──
        // A checkpoint round writes the new snapshot, points the task board at
        // it, and only then deletes the one it replaced — so the board is the
        // authority on which snapshots are live, and everything else is a
        // leftover. Finished tasks keep their last checkpoint for good (nothing
        // retires a board), and on 2026-10-27 that was 39,610 of 54,452 rows —
        // the 580 MB of the 924 MB the store costs, measured the same day. All
        // of it travels in the nightly backup whose restore the drill has to
        // finish inside a budget.
        //
        // The floor is the board pointer, and it is not a knob: a row a board
        // points at is the resume point, so a sweep that crossed it would answer
        // a well-formed question with a silent gap. A row no board names is a
        // leftover whatever its age — nothing reads this table by time.
        let checkpoint_max_rows = crate::checkpoint_cap::max_rows_from_env();
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let mut cap = crate::CheckpointCap::new(pool, checkpoint_max_rows)
                .with_database_volume(database_volume)
                .with_readings(retention_readings.clone())
                .with_deployment(deployment_name());
            if let Some(mb) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                cap = cap.with_metrics(mb);
            }
            let _handle = Arc::new(cap).spawn(shutdown.clone());
            if checkpoint_max_rows == 0 {
                info!("Checkpoint store: no capacity declared (max rows = 0)");
            } else {
                info!(checkpoint_max_rows, "Checkpoint store measuring started");
            }
        } else {
            info!("Checkpoint store measurement disabled (no PostgreSQL pool)");
        }

        // ── Database surface: the bounds the database itself carries ──
        //
        // The tree can be scanned for written constants and for deploy values,
        // and both of those scans are green on a database that still kills a
        // statement halfway. These are the server's own time bounds and the
        // tables autovacuum has fallen behind on; read-only, nothing adjusted.
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let mut surface = crate::DatabaseSurface::new(pool).with_deployment(deployment_name());
            if let Some(mb) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                surface = surface.with_metrics(mb);
            }
            let _handle = Arc::new(surface).spawn(shutdown);
            info!("Database surface measurement started");
        }

        // ── Storage pressure: ask the judge, record the changes ──
        //
        // The four conditions exist and the manual entry (`cogneva storage-pressure`)
        // can judge them, but nothing asked on a schedule — so a condition that went
        // past its line produced no fact, and "proposed" was indistinguishable from
        // "never looked". This loop is the asker: it records a `StoragePressureRaised`
        // only when the verdict's sets change, and leaves the decision to a person.
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let mut watch = crate::StoragePressureWatch::new(pool);
            if let Some(mb) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                watch = watch.with_metrics(mb);
            }
            if let Some(http) = ctx.consume_service::<dyn cog_core::HttpClient>() {
                watch = watch.with_http(http);
            }
            watch = watch.with_prometheus_url(std::env::var(cog_core::env::PROMETHEUS_URL).ok());
            let _handle = Arc::new(watch).spawn(shutdown);
            info!("Storage pressure judge started");
        }

        // ── Per-task event archive measurement ──
        // `cog_events` files each iteration of a task's agent loop so a run that
        // did not converge can be read back afterwards. Nothing removes rows
        // from it: both readers replay a task's events from offset zero, so a
        // deleted prefix answers a well-formed read with a gap that looks
        // exactly like the start of the run. The loop publishes how many rows,
        // how many streams, and how far back the archive reaches; what to do
        // about its growth is a decision against those readings.
        if let Some(pool) = self.pg_pool.clone() {
            let shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            let mut sweep = crate::TaskEventRetention::new(pool).with_deployment(deployment_name());
            if let Some(mb) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                sweep = sweep.with_metrics(mb);
            }
            let _handle = Arc::new(sweep).spawn(shutdown.clone());
            info!("Task event archive measurement started");
        } else {
            info!("Task event retention disabled (no PostgreSQL pool)");
        }

        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        info!("StoragePlugin shutdown");
        Ok(())
    }
}

/// The deployment this process belongs to, as the platform names it.
///
/// Read from the environment rather than from configuration because it is not
/// configuration: it is the name the deployment already carries, and the two
/// readings that need it are about *which* deployment is speaking. A value the
/// process is told by its own manifest is also the only one that cannot grow
/// per restart — a pod name would be an identity that changes on every rollout,
/// and the sample log keeps each series' newest row forever.
///
/// The manifest is where the name has to come from, and it has to be that
/// workload's own name. A pod label will not do: the label every pod carries is
/// the *application* name (`app.kubernetes.io/name`), and one application's
/// value is shared by every workload built from the same image — the security
/// gateway, the registry, the sandbox executor and the rollout jobs all answer
/// with the main deployment's, which is exactly the answer this label exists to
/// tell apart. A deployment that speaks under another's name writes the other's
/// series and the store's floor row goes to whichever wrote last.
///
/// Absent on a process whose platform never sets one; the readings then go out
/// unlabelled, which is the same shape as before this existed.
fn deployment_name() -> String {
    std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV).unwrap_or_default()
}

/// Build the object backend named by `providers.storage.provider`.
///
/// The provider string has always been this config's switch, but the code
/// ignored it and always built a local file backend — so an S3-compatible
/// deployment stored objects on the pod's own disk, where a second replica
/// could not see them and a restart on another node lost them. An unknown
/// provider is a hard error rather than a silent fallback, for the same
/// reason: falling back is how the misconfiguration stayed invisible.
pub fn build_object_backend(
    storage: &cog_core::ProviderConfig,
    data_dir: &str,
    http_client: Option<Arc<dyn cog_core::HttpClient>>,
) -> cog_core::SFResult<Arc<dyn cog_core::ObjectBackend>> {
    let opt = |key: &str| {
        storage
            .options
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let required = |key: &str| {
        opt(key).ok_or_else(|| {
            cog_core::SFError::Config(format!(
                "providers.storage.options.{} is required for provider '{}'",
                key, storage.provider
            ))
        })
    };

    match storage.provider.as_str() {
        "local-fs" => {
            let base = opt("base_path").unwrap_or_else(|| data_dir.to_string());
            Ok(Arc::new(crate::FileObjectBackend::new(
                std::path::Path::new(&base),
            )))
        }
        // MinIO and SeaweedFS both speak the S3 REST API; only the endpoint
        // differs, so they share one code path.
        "s3" | "minio" | "seaweedfs" => {
            let endpoint = required("endpoint")?;
            let bucket = required("bucket")?;
            let region = opt("region").unwrap_or_else(|| "us-east-1".to_string());
            let access_key = required("access_key")?;
            let secret_key = required("secret_key")?;
            // Every S3 call fails without a client, so refuse to publish a
            // backend that can never work instead of failing later per call.
            let client = http_client.ok_or_else(|| {
                cog_core::SFError::Config(format!(
                    "providers.storage.provider='{}' needs an HttpClient, but none was published",
                    storage.provider
                ))
            })?;
            Ok(Arc::new(
                crate::S3ObjectBackend::new(endpoint, region, bucket, access_key, secret_key)
                    .with_client(client),
            ))
        }
        other => Err(cog_core::SFError::Config(format!(
            "Unknown providers.storage.provider '{}'; expected one of: local-fs, s3, minio, seaweedfs",
            other
        ))),
    }
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "storage",
    // The S3 object backend needs an HttpClient during init, and plugins in
    // the same layer init in parallel. Declaring the edge puts storage in a
    // later layer than net so the client is published before it is consumed.
    requires: &["net"],
    optional_requires: &[],
    factory: || Box::new(StoragePlugin::new()),
};

/// How many PostgreSQL pools one process opens against the same database.
///
/// The four below, plus the summary layer's own pool in `cog-memory`: that one
/// opens from the endpoint this plugin publishes, so it is spending from the
/// same division and the divisor has to count it. Leaving it out would give
/// every pool a share of a total one too large, and the overrun is paid by
/// whichever component asks for a connection last.
// cap: fixed — 每个池分的是总数的一份，漏掉它每个池都按一个大了一的总量分，超支由最后要连接的那个组件付
// keep: 删掉后每个池按一个大了一的总量分，超支由最后要连接的组件付；由「每个池分总数的一份」兜住
const POSTGRES_POOL_COUNT: u32 = 5;

/// How long a read notification stays in the table.
///
/// Longer than the LLM exchange ledger's 30 days because these rows are read by
/// people rather than by joins: a bell that forgets what happened last month is
/// still usable, but the history is the only record of what was announced.
// cap: fixed — 比 LLM 交换台账的 30 天长，因为这些行是给人读的而不是给 join 用的；铃忘了上月的事还能用，但历史是唯一记下「宣布过什么」的东西
// keep: 删掉后铃的历史与 LLM 台账同长短，上月宣布过什么就没人记得；由「这些行是给人读的」兜住
const NOTIFICATION_KEEP_DAYS: i64 = 90;

/// The server's own connection ceiling and its superuser reserve.
///
/// Read from the server rather than from our own configuration: the numbers
/// that bind a pool are not the ones we set, they are the ones the database
/// will honour when every process sharing it asks at once.
/// Render a database URL with its password replaced.
///
/// This text reaches Pod status and logs, where anyone with `get pods` can
/// read it. The host and database stay visible because they are what a reader
/// needs to identify the target; the userinfo (which credential this is) and
/// every password form do not. Dropping the whole userinfo rather than masking
/// its password is deliberate: a password is one parsing bug away from being
/// printed again, and no log reader needs to know the role it belonged to.
fn redact_database_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return redact_query_passwords(url);
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    format!("{scheme}://{host}{}", redact_query_passwords(tail))
}

/// Catch `?password=...` / `&sslpassword=...` in a URL tail or in an error
/// string that quotes only the query.
fn redact_query_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = find_password_key(rest) {
        let (before, from_key) = rest.split_at(index + "password=".len());
        out.push_str(before);
        let value_end = from_key
            .find(['&', '#', ' ', '"', '\'', ')', ','])
            .unwrap_or(from_key.len());
        out.push_str("***");
        rest = &from_key[value_end..];
    }
    out.push_str(rest);
    out
}

fn find_password_key(text: &str) -> Option<usize> {
    let mut offset = 0;
    let mut rest = text;
    loop {
        let password = rest.find("password=")?;
        let key_start = password + offset;
        let before = rest[..password].chars().next_back();
        if before.is_none_or(|c| matches!(c, '?' | '&' | ';')) {
            return Some(key_start);
        }
        offset = key_start + "password=".len();
        rest = &text[offset..];
    }
}

/// Redact both the URL itself and any bare password it carries from an error
/// string. A driver can quote the URL, the query, or only the secret.
fn redact_error_text(text: &str, url: &str) -> String {
    let mut out = text.to_string();
    let redacted_url = redact_database_url(url);
    if out.contains(url) {
        out = out.replace(url, &redacted_url);
    }
    for secret in database_url_secrets(url) {
        if !secret.is_empty() {
            out = out.replace(&secret, "***");
        }
    }
    redact_query_passwords(&out)
}

fn database_url_secrets(url: &str) -> Vec<String> {
    let mut secrets = Vec::new();
    if let Some((_, rest)) = url.split_once("://") {
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            if let Some((_, password)) = userinfo.split_once(':') {
                secrets.push(password.to_string());
            }
        }
    }
    let mut rest = url;
    while let Some(index) = find_password_key(rest) {
        let from_key = &rest[index + "password=".len()..];
        let value_end = from_key
            .find(['&', '#', ' ', '"', '\'', ')', ','])
            .unwrap_or(from_key.len());
        secrets.push(from_key[..value_end].to_string());
        rest = &from_key[value_end..];
    }
    secrets
}

async fn server_connection_ceiling(url: &str) -> Option<(u32, u32)> {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(CONNECTION_ACQUIRE_TIMEOUT)
        .connect(url)
        .await
        .map_err(|err| {
            let detail = redact_error_text(&err.to_string(), url);
            tracing::debug!(error = %detail, "连不上库，读不到服务端的连接上限")
        })
        .ok()?;
    let max = sqlx::query_scalar::<_, i64>(
        "select setting::bigint from pg_settings where name = 'max_connections'",
    )
    .fetch_one(&pool)
    .await
    .map_err(|err| tracing::debug!(error = ?err, "读不到服务端的连接上限"))
    .ok();
    let reserved = sqlx::query_scalar::<_, i64>(
        "select setting::bigint from pg_settings where name = 'superuser_reserved_connections'",
    )
    .fetch_one(&pool)
    .await
    .map_err(|err| tracing::debug!(error = ?err, "读不到服务端的连接上限"))
    .ok();
    pool.close().await;
    match (max, reserved) {
        (Some(max), Some(reserved)) if max > 0 => Some((max as u32, reserved.clamp(0, max) as u32)),
        _ => None,
    }
}

/// How many connections one pool may hold when the server's ceiling is binding.
///
/// The ceiling is the server's allowance minus the reserve kept for
/// superusers, divided among the processes expected to share it and among
/// this process's pools. A pool that is refused cannot borrow from a sibling
/// pool's idle connections, so only the quotient keeps the sum under the
/// server's limit.
fn per_pool_ceiling(server_max: u32, reserved: u32, processes: u32, pools: u32) -> u32 {
    let available = server_max.saturating_sub(reserved);
    let sharing = processes.max(1).saturating_mul(pools.max(1));
    (available / sharing).max(1)
}

/// Which of the two bounds decided, and the value it decided.
///
/// The value alone cannot say where it came from: when the configured ceiling
/// equals the derived one, both answers produce it, and calling that "server"
/// would name a source that did not decide anything. The gauge exists to say
/// which bound was in force, so equality gets its own label rather than being
/// folded into the arm that happens to be checked first.
fn bound_and_source(configured: u32, derived: u32) -> (u32, &'static str) {
    match derived.cmp(&configured) {
        std::cmp::Ordering::Less => (derived, "server"),
        std::cmp::Ordering::Greater => (configured, "config_lower"),
        std::cmp::Ordering::Equal => (derived, "tied"),
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn a_database_url_keeps_its_host_and_database_and_loses_every_credential() {
        assert_eq!(
            redact_database_url("postgres://cog_app:s3cret@db:5432/cogneva"),
            "postgres://db:5432/cogneva"
        );
        assert_eq!(
            redact_database_url("postgres://db:5432/cogneva"),
            "postgres://db:5432/cogneva"
        );
        assert_eq!(
            redact_database_url("postgres://db/cogneva?sslmode=require&password=s3cret"),
            "postgres://db/cogneva?sslmode=require&password=***"
        );
        // No path: a naive last-segment read would print the whole authority,
        // password included. The host is the only thing that may survive.
        assert_eq!(
            redact_database_url("postgres://cog_app:s3cret@db:5432"),
            "postgres://db:5432"
        );
    }

    #[test]
    fn an_error_string_cannot_carry_the_url_or_the_bare_password() {
        let url = "postgres://cog_app:s3cret@db:5432/cogneva";
        let error =
            format!("Failed to create PostgreSQL pool for {url}: pool timed out (password s3cret)");
        let redacted = redact_error_text(&error, url);
        assert!(!redacted.contains("s3cret"), "{redacted}");
        assert!(!redacted.contains(url), "{redacted}");
        assert!(redacted.contains("postgres://db:5432/cogneva"));
        assert!(redacted.contains("password ***"));
    }

    /// The bytes a reader could copy out of a log: no password form survives,
    /// not the userinfo one, not the percent-encoded one, not the query one.
    #[test]
    fn pool_messages_never_carry_the_password() {
        for url in [
            "postgres://cog_app:s3cret@db:5432/cogneva",
            "postgres://cog_app:s3cret@db:5432",
            "postgres://cog_app:p%40ss%3Aw0rd@db:5432/cogneva",
            "postgres://db/cogneva?password=s3cret&sslmode=require",
        ] {
            let redacted = redact_database_url(url);
            assert!(!redacted.contains("s3cret"), "{redacted}");
            assert!(!redacted.contains("p%40ss"), "{redacted}");
            assert!(!redacted.contains("w0rd"), "{redacted}");
            let error = format!("error communicating with database: {url}");
            let detail = redact_error_text(&error, url);
            assert!(!detail.contains("s3cret"), "{detail}");
            assert!(!detail.contains("p%40ss"), "{detail}");
            assert!(!detail.contains("w0rd"), "{detail}");
        }
    }

    #[test]
    fn a_query_password_in_an_unrelated_error_is_redacted() {
        let error = "connect failed: postgres://db/cogneva?password=s3cret&sslmode=disable";
        let redacted = redact_error_text(error, "postgres://db/cogneva");
        assert!(!redacted.contains("s3cret"), "{redacted}");
        assert!(redacted.contains("password=***"), "{redacted}");
    }

    #[test]
    fn the_budget_is_the_servers_allowance_divided_by_every_pool_that_shares_it() {
        // 100 - 3 reserved, two processes, four pools each: twelve apiece.
        assert_eq!(per_pool_ceiling(100, 3, 2, 4), 12);
        // One process alone can take a quarter of the allowance.
        assert_eq!(per_pool_ceiling(100, 3, 1, 4), 24);
    }

    #[test]
    fn a_tiny_server_still_yields_a_pool_that_can_work() {
        assert_eq!(per_pool_ceiling(3, 3, 2, 4), 1);
        assert_eq!(per_pool_ceiling(0, 0, 2, 4), 1);
    }

    #[test]
    fn the_configured_ceiling_is_only_an_upper_bound() {
        let configured = 50;
        let derived = per_pool_ceiling(100, 3, 2, 4);
        assert_eq!(configured.min(derived), 12);
        let small_configured = 4;
        assert_eq!(small_configured.min(derived), 4);
    }

    #[test]
    fn every_source_label_the_code_can_emit_is_named_in_the_help_text() {
        let help = cog_core::metric_help_text(
            cog_core::MetricType::Gauge,
            cog_core::metric_names::PG_POOL_MAX_CONNECTIONS.as_str(),
        );
        // Every label value a reader can meet is described there; a new arm
        // added without a sentence would otherwise reach the store as an
        // unexplained word.
        for (configured, derived) in [(50, 12), (4, 12), (12, 12)] {
            let (_, source) = bound_and_source(configured, derived);
            assert!(
                help.contains(source),
                "help text does not name source={source}"
            );
        }
        // The unreadable case does not come out of that function, so it is
        // named here rather than inferred.
        assert!(help.contains("server_unreadable"));
    }

    #[test]
    fn equal_values_do_not_make_the_server_the_source() {
        // The derived quotient is tighter, so it decided.
        assert_eq!(bound_and_source(50, 12), (12, "server"));
        // A lower configured value decided, and that is a choice, not a
        // failure to read the server.
        assert_eq!(bound_and_source(4, 12), (4, "config_lower"));
        // Both produce the same value; neither bound decided it, so naming
        // the server would misreport the provenance.
        assert_eq!(bound_and_source(12, 12), (12, "tied"));
    }

    #[tokio::test]
    async fn a_transient_startup_failure_is_retried_until_the_database_answers() {
        let shutdown = cog_core::ShutdownSignal::new();
        let mut attempts = 0u64;
        let mut observed = Vec::new();
        let value = retry_startup_connect(
            std::time::Duration::ZERO,
            Some(&shutdown),
            || {
                attempts += 1;
                let n = attempts;
                async move {
                    if n < 3 {
                        Err(format!("not ready {n}"))
                    } else {
                        Ok("pool")
                    }
                }
            },
            |attempt, detail| observed.push((attempt, detail.to_string())),
        )
        .await
        .expect("the retry must return once the attempt succeeds");
        assert_eq!(value, "pool");
        assert_eq!(attempts, 3);
        assert_eq!(observed.len(), 2);
    }

    #[tokio::test]
    async fn a_shutdown_request_stops_the_startup_retry() {
        let shutdown = cog_core::ShutdownSignal::new();
        shutdown.trigger();
        let mut attempts = 0u64;
        let error = retry_startup_connect(
            std::time::Duration::from_secs(1),
            Some(&shutdown),
            || {
                attempts += 1;
                async { Err::<(), String>("down".to_string()) }
            },
            |_, _| {},
        )
        .await
        .expect_err("shutdown must stop retrying a database that never answers");
        assert!(error.contains("shutdown requested"), "{error}");
        assert_eq!(attempts, 1);
    }
}
