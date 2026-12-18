//! Configuration loader for the cogneva binary.
//! Implements the 5-layer config stack:
//! Layer 0: Hard-coded defaults (`Config::default()`)
//! Layer 1: Base config file (`/etc/cogneva/cogneva.json` or `COGNEVA_CONFIG_PATH`)
//! Layer 2: Environment-specific config (`cogneva.{env}.json`)
//! Layer 3: Environment variables (`Config::from_env()`)
//! Layer 4: Runtime overrides (future)
//! This module lives in the binary crate because file I/O does not belong in
//! `cog-core`.
//! **架构定位**：`cog-core::Config` 只保留领域层通用配置；业务 crate 特有的
//! 配置（supervisor、hook_engine、metrics）定义在
//! 本模块的 `AppConfig` 中，通过 `#[serde(flatten)]` 与 core 配置平铺共存，
//! 既保持了 `cog-core` 的纯净，又保留了 `cogneva.json` 的动态丰富配置能力。

use cog_core::{Config, SFResult, SecretProvider};
use std::collections::{BTreeMap, HashMap};
use std::ops::Deref;

/// Default system-wide config path (FHS).
/// 配置文档的默认位置：`COGNEVA_CONFIG_PATH` 没给时读这里。
pub fn default_config_path() -> String {
    cog_core::paths::config_file()
}

// ---------------------------------------------------------------------------
// AppConfig — thin wrapper around cog-core::Config for the binary layer
// ---------------------------------------------------------------------------

/// Binary-layer config wrapper.
/// `core` contains the full `cog-core::Config` (now including all business
/// sections).  `#[serde(flatten)]` keeps the JSON/TOML representation flat.
/// `Deref<Target = Config>` lets existing `config.app.name` etc. keep working.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(flatten)]
    pub core: Config,
}

impl Deref for AppConfig {
    type Target = Config;
    fn deref(&self) -> &Config {
        &self.core
    }
}

/// The built-in env mapping — the table used when no config document is found.
///
/// It is **not** the only spelling of this table: a deployment ships the same
/// name→path table inside `cogneva.json` (`env`), and [`apply_env_overrides`]
/// applies both. One table alone leaves whichever names the other one knows
/// dead in the mode it does not cover — a manifest that sets
/// `COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED=false` against a table that never
/// heard of it changes nothing, and "the switch is off" reads exactly like
/// "the switch does nothing". The tests below hold every shipped spelling (this
/// one, the chart document, the ConfigMap blob that carries it) to one account
/// of each name.
fn default_env_mappings() -> HashMap<String, String> {
    let mut m = HashMap::new();
    // app
    m.insert(cog_core::env::APP_NAME.into(), "app.name".into());
    m.insert(cog_core::env::APP_VERSION.into(), "app.version".into());
    m.insert(cog_core::env::LOG_LEVEL.into(), "app.log_level".into());
    m.insert(cog_core::paths::DATA_DIR_ENV.into(), "app.data_dir".into());
    m.insert(cog_core::paths::APP_DIR_ENV.into(), "app.app_dir".into());
    // providers
    m.insert(
        cog_core::env::DB_PROVIDER.into(),
        "providers.db.provider".into(),
    );
    m.insert(
        cog_core::env::PG_PROVIDER.into(),
        "providers.pg.provider".into(),
    );
    m.insert(
        cog_core::env::MEDIA_PROVIDER.into(),
        "providers.media.provider".into(),
    );
    m.insert(
        cog_core::env::STORAGE_PROVIDER.into(),
        "providers.storage.provider".into(),
    );
    m.insert(
        "COGNEVA_WIKI_PROVIDER".into(),
        "providers.wiki.provider".into(),
    );
    // dag_executor / gateway
    m.insert(
        cog_core::env::REDIS_URL.into(),
        "dag_executor.redis_url".into(),
    );
    m.insert("COGNEVA_NATS_URL".into(), "dag_executor.nats.urls.0".into());
    m.insert(
        "COGNEVA_NATS_USERNAME".into(),
        "dag_executor.nats.auth.username".into(),
    );
    m.insert(
        "COGNEVA_NATS_PASSWORD".into(),
        "dag_executor.nats.auth.password".into(),
    );
    m.insert(
        "COGNEVA_NATS_TOKEN".into(),
        "dag_executor.nats.auth.token".into(),
    );
    m.insert(
        "COGNEVA_NATS_TLS_ENABLED".into(),
        "dag_executor.nats.tls.enabled".into(),
    );
    m.insert(
        cog_core::env::WORKSPACE_ID.into(),
        "dag_executor.workspace_id".into(),
    );
    m.insert(
        cog_core::env::CONSUMER_GROUP.into(),
        "dag_executor.consumer_group".into(),
    );
    m.insert(
        "COGNEVA_ARCHIVE_ENABLED".into(),
        "dag_executor.archive_enabled".into(),
    );
    m.insert(
        "COGNEVA_ARCHIVE_AFTER_SECS".into(),
        "dag_executor.archive_after_secs".into(),
    );
    m.insert(
        "COGNEVA_ARCHIVE_POLL_INTERVAL_SECS".into(),
        "dag_executor.archive_poll_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_DECOMPOSITION_MAX_ATTEMPTS".into(),
        "dag_executor.decomposition_max_attempts".into(),
    );
    m.insert(
        cog_core::env::ENV_DECOMPOSITION_ORPHAN_WATCH_ENABLED.into(),
        "dag_executor.decomposition_orphan_watch_enabled".into(),
    );
    m.insert(
        "COGNEVA_DECOMPOSITION_ORPHAN_POLL_INTERVAL_SECS".into(),
        "dag_executor.decomposition_orphan_poll_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_DECOMPOSITION_ORPHAN_STALL_AFTER_SECS".into(),
        "dag_executor.decomposition_orphan_stall_after_secs".into(),
    );
    m.insert(
        "COGNEVA_DECOMPOSITION_ORPHAN_ALERT_DWELL_SECS".into(),
        "dag_executor.decomposition_orphan_alert_dwell_secs".into(),
    );
    m.insert(
        "COGNEVA_RESULT_CLAIM_IDLE_SECS".into(),
        "dag_executor.result_claim_idle_secs".into(),
    );
    m.insert(
        "COGNEVA_RESULT_CLAIM_INTERVAL_SECS".into(),
        "dag_executor.result_claim_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_RESULT_CLAIM_BATCH".into(),
        "dag_executor.result_claim_batch".into(),
    );
    m.insert(
        "COGNEVA_DAG_TASK_LEASE_SECS".into(),
        "dag_executor.task_lease_secs".into(),
    );
    m.insert(
        "COGNEVA_DAG_TASK_CHECKPOINT_INTERVAL_SECS".into(),
        "dag_executor.task_checkpoint_interval_secs".into(),
    );
    m.insert(cog_core::env::HTTP_PORT.into(), "gateway.http_port".into());
    m.insert(cog_core::env::WS_PORT.into(), "gateway.ws_port".into());
    m.insert(
        cog_core::env::METRICS_PORT.into(),
        "gateway.metrics_port".into(),
    );
    // Throwaway demo images flip the no-user-store demo login via env;
    // production installs leave it unset (false).
    m.insert(
        "COGNEVA_DEMO_LOGIN_ENABLED".into(),
        "gateway.demo_login_enabled".into(),
    );
    // raw_logger
    m.insert(
        "COGNEVA_RAW_LOGGER_ENABLED".into(),
        "raw_logger.enabled".into(),
    );
    m.insert(
        "COGNEVA_RAW_LOGGER_BASE_DIR".into(),
        "raw_logger.base_dir".into(),
    );
    m.insert(
        "COGNEVA_RAW_LOGGER_BUFFER_SIZE".into(),
        "raw_logger.max_buffer_size".into(),
    );
    m.insert(
        "COGNEVA_RAW_LOGGER_FLUSH_INTERVAL_SECS".into(),
        "raw_logger.flush_interval_secs".into(),
    );
    // metrics
    m.insert(
        "COGNEVA_METRICS_SAMPLE_MAX_ROWS".into(),
        "metrics.sample_max_rows".into(),
    );
    // memory
    // tier_migrator
    m.insert(
        "COGNEVA_TIER_MIGRATOR_ENABLED".into(),
        "tier_migrator.enabled".into(),
    );
    m.insert(
        "COGNEVA_TIER_HOT_DURATION_SECS".into(),
        "tier_migrator.hot_duration_secs".into(),
    );
    m.insert(
        "COGNEVA_TIER_WARM_DURATION_SECS".into(),
        "tier_migrator.warm_duration_secs".into(),
    );
    m.insert(
        "COGNEVA_TIER_SCAN_INTERVAL_SECS".into(),
        "tier_migrator.scan_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_TIER_COLD_KEY_PREFIX".into(),
        "tier_migrator.cold_key_prefix".into(),
    );
    m.insert(
        "COGNEVA_TIER_TRACE_SCAN_BATCH".into(),
        "tier_migrator.trace_scan_batch".into(),
    );
    // observability exporters
    // business-specific
    m.insert("COGNEVA_METRICS_ENABLED".into(), "metrics.enabled".into());
    m.insert(
        "COGNEVA_SUPERVISOR_HEALTH_INTERVAL_SECS".into(),
        "supervisor.health_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_SUPERVISOR_QUOTA_INTERVAL_SECS".into(),
        "supervisor.quota_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_HOOK_ENGINE_DEDUP_WINDOW_SECS".into(),
        "hook_engine.dedup_window_secs".into(),
    );
    // self_evolution
    m.insert(
        "COGNEVA_SELF_EVOLUTION_ENABLED".into(),
        "self_evolution.enabled".into(),
    );
    m.insert(
        cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED.into(),
        "self_evolution.executor_enabled".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_AUTO_APPLY".into(),
        "self_evolution.auto_apply".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_AUTO_DEPLOY".into(),
        "self_evolution.auto_deploy".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_SANDBOX_MODE".into(),
        "self_evolution.sandbox_mode".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_FORCE_AUTONOMOUS".into(),
        "self_evolution.force_autonomous".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_MANUAL_APPROVE".into(),
        "self_evolution.manual_approve".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_SWITCH_MODE".into(),
        "self_evolution.switch_mode".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_CHANGE_DIR".into(),
        "self_evolution.change_dir".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_BINARY_DIR".into(),
        "self_evolution.binary_dir".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_BACKUP_DIR".into(),
        "self_evolution.backup_dir".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_POLL_INTERVAL_SECS".into(),
        "self_evolution.poll_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_SCHEMA_REPAIR_INTERVAL_SECS".into(),
        "self_evolution.schema_repair_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_ROOT".into(),
        "self_evolution.workspaces.root".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_TARGET_DIR".into(),
        "self_evolution.workspaces.target_dir".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_EPHEMERAL_TTL_SECS".into(),
        "self_evolution.workspaces.ephemeral_ttl_secs".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_ORPHAN_BRANCH_TTL_SECS".into(),
        "self_evolution.workspaces.orphan_branch_ttl_secs".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_CACHE_SCAN_INTERVAL_SECS".into(),
        "self_evolution.workspaces.cache_scan_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_SELF_EVOLUTION_WORKSPACES_TARGET_MAX_BYTES".into(),
        "self_evolution.workspaces.target_max_bytes".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_ENABLED".into(),
        "self_evolution.build_gate.enabled".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_MAX_CONCURRENT".into(),
        "self_evolution.build_gate.max_concurrent".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_WAIT_SECS".into(),
        "self_evolution.build_gate.wait_secs".into(),
    );
    m.insert(
        cog_core::paths::BUILD_GATE_LOCK_DIR_ENV.into(),
        "self_evolution.build_gate.lock_dir".into(),
    );
    // 闸门推导界的那十个读数：构建吃多少核与内存、宿主要留住多少、多安静
    // 算安静、两次决定之间隔多久。它们量的是**这台机器**，所以部署能改；
    // 常量改不了，只会在换一台机器之后照旧成立而变错。
    m.insert(
        "COGNEVA_BUILD_GATE_BUILD_DEMAND_CORES".into(),
        "self_evolution.build_gate.build_demand_cores".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_BUILD_PEAK_RSS_MIB".into(),
        "self_evolution.build_gate.build_peak_rss_mib".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_MEM_FLOOR_MIB".into(),
        "self_evolution.build_gate.mem_floor_mib".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_IO_STALL_BUDGET_PCT".into(),
        "self_evolution.build_gate.io_stall_budget_pct".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_CPU_CALM_PCT".into(),
        "self_evolution.build_gate.cpu_calm_pct".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_IO_CALM_PCT".into(),
        "self_evolution.build_gate.io_calm_pct".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_MEM_CALM_PCT".into(),
        "self_evolution.build_gate.mem_calm_pct".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_BOUND_WINDOW_SECS".into(),
        "self_evolution.build_gate.bound_window_secs".into(),
    );
    m.insert(
        "COGNEVA_BUILD_GATE_CPU_SAMPLE_GAP_MS".into(),
        "self_evolution.build_gate.cpu_sample_gap_ms".into(),
    );
    m.insert(
        cog_core::paths::BUILD_GATE_RESERVE_FRESH_SECS_ENV.into(),
        "self_evolution.build_gate.reserve_fresh_secs".into(),
    );
    // system
    m.insert(
        "COGNEVA_SKILL_HOT_RELOAD_INTERVAL_SECS".into(),
        "system.skill_hot_reload_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_LOOP_RESTART_MAX_CONSECUTIVE".into(),
        "system.loop_restart_max_consecutive".into(),
    );
    m.insert(
        "COGNEVA_LOOP_RESTART_BACKOFF_FLOOR_SECS".into(),
        "system.loop_restart_backoff_floor_secs".into(),
    );
    m.insert(
        "COGNEVA_PARTITION_MAINTENANCE_INTERVAL_SECS".into(),
        "system.partition_maintenance_interval_secs".into(),
    );
    m.insert(
        "COGNEVA_PATTERN_DB_MAX_SIZE".into(),
        "system.pattern_db_max_size".into(),
    );
    m.insert(
        "COGNEVA_PATTERN_MAX_AGE_DAYS".into(),
        "system.pattern_max_age_days".into(),
    );
    // gateway
    m.insert(
        "COGNEVA_WEBSOCKET_TIMEOUT_SECS".into(),
        "gateway.websocket_timeout_secs".into(),
    );
    m.insert(
        "COGNEVA_WEBSOCKET_INACTIVITY_TIMEOUT_SECS".into(),
        "gateway.websocket_inactivity_timeout_secs".into(),
    );
    m.insert(
        "COGNEVA_NOTIFICATION_LIMIT".into(),
        "gateway.notification_limit".into(),
    );
    m.insert(
        "COGNEVA_REQUEST_TIMEOUT_SECS".into(),
        "gateway.request_timeout_secs".into(),
    );
    m.insert(
        cog_core::env::CONTRIBUTION_OAUTH_REFRESH_INTERVAL_SECS.into(),
        "gateway.contribution_oauth_refresh_interval_secs".into(),
    );
    m.insert(
        cog_core::env::CONTRIBUTION_OAUTH_REFRESH_THRESHOLD_SECS.into(),
        "gateway.contribution_oauth_refresh_threshold_secs".into(),
    );
    m.insert(
        cog_core::env::NOTIFICATION_WEBHOOK_URL.into(),
        "gateway.notification_webhook_url".into(),
    );
    // The platform robots answer to an address just like the generic webhook
    // does. Without a mapping a dispatcher that exists in code has no way in
    // from any deployment, and that reads as "no address configured" — a
    // legitimate state — rather than as an unreachable feature.
    m.insert(
        cog_core::env::NOTIFICATION_DINGTALK_URL.into(),
        "gateway.notification_dingtalk.webhook_url".into(),
    );
    m.insert(
        cog_core::env::NOTIFICATION_FEISHU_URL.into(),
        "gateway.notification_feishu.webhook_url".into(),
    );
    m.insert(
        cog_core::env::NOTIFICATION_WECHAT_WORK_URL.into(),
        "gateway.notification_wechat_work.webhook_url".into(),
    );
    // 以上四条都只是地址。平台机器人的**验签密钥**没有投递键，也不该有：密钥只
    // 住在安全网关，业务侧要签名时向网关借。这里能配的是一个借签名的地方。
    //
    // 键名取自契约里的常量而不是在这里再写一遍：那个常量是这条借用面在 Rust 侧
    // 唯一的拼写，部署清单里的字面量由它钉住（有门禁读它俩比对），在这里手写一份
    // 就多了一处会漂的拼写。
    m.insert(
        cog_core::contract::platform_sign::SIGN_BASE_ENV.into(),
        "gateway.notification_sign_base".into(),
    );
    // tuning
    // agent_pool
    // multi_backend_consumer
    m.insert(
        "COGNEVA_MULTI_BACKEND_CONSUMER_ENABLED".into(),
        "multi_backend_consumer.enabled".into(),
    );
    m.insert(
        "COGNEVA_MULTI_BACKEND_CONSUMER_CHANNEL".into(),
        "multi_backend_consumer.channel".into(),
    );
    m.insert(
        "COGNEVA_MULTI_BACKEND_CONSUMER_GROUP".into(),
        "multi_backend_consumer.group".into(),
    );
    m.insert(
        "COGNEVA_MULTI_BACKEND_CONSUMER_RETRY_INTERVAL_SECS".into(),
        "multi_backend_consumer.retry_interval_secs".into(),
    );
    // github_integration
    m
}

impl Default for AppConfig {
    fn default() -> Self {
        let core = Config {
            env: default_env_mappings(),
            ..Default::default()
        };
        Self { core }
    }
}

// ---------------------------------------------------------------------------
// Conversions to business-crate config types
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Load functions
// ---------------------------------------------------------------------------

/// Read one config file layer.
///
/// A file that is simply absent contributes nothing and is not an error — that
/// is the normal state of optional layers. A file that **exists** but cannot be
/// read or parsed is an error: reporting it as an empty layer would let a
/// truncated write (editors and `File::create` both truncate before writing)
/// or a half-swapped configmap volume masquerade as a valid, near-empty
/// configuration.
fn read_config_layer(path: &str) -> SFResult<Option<serde_json::Value>> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(cog_core::SFError::Config(format!(
                "config file {path} is unreadable: {e}"
            )))
        }
    };
    let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
        cog_core::SFError::Config(format!("config file {path} is not valid JSON: {e}"))
    })?;
    interpolate_env_vars(&mut value);
    Ok(Some(value))
}

/// Apply one layer's JSON on top of the config accumulated so far.
fn apply_config_layer(
    config: AppConfig,
    path: &str,
    value: serde_json::Value,
) -> SFResult<AppConfig> {
    let merged = merge_config_value(serde_json::to_value(&config).unwrap_or_default(), value)
        .map_err(|e| {
            cog_core::SFError::Config(format!("config file {path} cannot be merged: {e}"))
        })?;
    serde_json::from_value::<AppConfig>(merged).map_err(|e| {
        cog_core::SFError::Config(format!("config file {path} does not match the schema: {e}"))
    })
}

/// Load configuration using the full 5-layer stack, reporting a config file
/// that exists but cannot be used.
///
/// Callers that must distinguish "loaded" from "fell back to defaults" — the
/// hot-reload watcher in particular — use this. Boot-time callers that only
/// need a usable config use [`load`].
pub fn try_load() -> SFResult<AppConfig> {
    let mut config = AppConfig::default();

    // Layer 1: base config file
    let base_path = cog_core::paths::config_file();
    if let Some(base_value) = read_config_layer(&base_path)? {
        config = apply_config_layer(config, &base_path, base_value)?;
    }

    // Layer 2: environment-specific config
    let env = std::env::var(cog_core::env::RUN_ENV).unwrap_or_else(|_| "development".into());
    let env_path = base_path.replace(".json", &format!(".{env}.json"));
    if env_path != base_path {
        if let Some(env_value) = read_config_layer(&env_path)? {
            config = apply_config_layer(config, &env_path, env_value)?;
        }
    }

    // Layer 3: environment variables — apply directly so unset vars do not
    // overwrite values already loaded from files.
    apply_env_overrides(&mut config);

    Ok(config)
}

/// Load configuration using the full 5-layer stack, falling back to defaults
/// when no usable config is found. The fallback is logged: a silent default is
/// indistinguishable from a configured one downstream.
pub fn load() -> AppConfig {
    match try_load() {
        Ok(config) => config,
        Err(e) => {
            tracing::warn!("Falling back to default configuration: {e}");
            // Layer 3 still applies: env vars are the last-resort configuration
            // surface and must survive an unusable file.
            let mut config = AppConfig::default();
            apply_env_overrides(&mut config);
            config
        }
    }
}

/// Build an [`AppConfig`] from environment variables only.
#[allow(dead_code)]
pub fn from_env() -> AppConfig {
    let mut config = AppConfig::default();
    apply_env_overrides(&mut config);
    config
}

/// Apply environment-variable overrides to an existing [`AppConfig`].
/// Reads the `env` field (env-var name → JSON dot-path), fetches each
/// variable from the process environment and writes it into the matching
/// config path. No env-var names are hard-coded here: both halves of the
/// table apply — the one the loaded document carries and the built-in
/// [`default_env_mappings`]. A document does not replace the built-in table,
/// it supplements it: the merge below decides that, and the file-layer gate in
/// the tests pins what it implies.
pub fn apply_env_overrides(config: &mut AppConfig) {
    let mut value = match serde_json::to_value(&*config) {
        Ok(v) => v,
        Err(_) => return,
    };

    // Both spellings of the table apply, not whichever one happens to be
    // non-empty. A deployment ships its own map inside the config document, so
    // taking that map *instead of* the built-in one silently kills every name
    // only the built-in table knows: the manifest sets the variable, nothing
    // reads it, and the only visible symptom is a setting that appears to have
    // no effect. The document wins on a name both know, because it is the one
    // the operator edits; the built-in table fills in the rest. Sorted so that
    // two variables aimed at one path resolve the same way on every run.
    let mut merged: BTreeMap<String, String> = default_env_mappings().into_iter().collect();
    for (name, path) in &config.env {
        merged.insert(name.clone(), path.clone());
    }
    let mappings: Vec<(String, String)> = merged.into_iter().collect();

    // 写下去之前先记下文档在这条路径上原本写着什么：env 赢，所以文档那一份在
    // 这个进程里谁都不读，而这件事原先只有把两份文件摊开对看才看得出来——进程
    // 自己知道两边的值，却一个字都不说。
    let mut applied: Vec<(String, Option<String>, String)> = Vec::new();
    for (env_key, path) in mappings {
        if let Ok(env_val) = std::env::var(&env_key) {
            applied.push((
                path.clone(),
                documented_text_at(&value, &path),
                env_val.clone(),
            ));
            cog_core::config::set_json_path(&mut value, &path, &env_val);
        }
    }
    let replaced = replaced_documented_paths(&applied);
    if !replaced.is_empty() {
        // 只点名路径，不打印值：这些变量里既有端口也有密钥，日志里出现的是
        // 「哪一条被 env 层顶掉了」，不是被顶掉的那个词。
        tracing::info!(
            paths = ?replaced,
            "env layer replaced documented values; the document's value is not used in this process"
        );
    }

    // Special case: if wiki provider was set via env, auto-enable it.
    if let Some(serde_json::Value::Object(wiki)) =
        value.get_mut("providers").and_then(|p| p.get_mut("wiki"))
    {
        if wiki
            .get("provider")
            .and_then(|v| v.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false)
        {
            wiki.insert("enabled".into(), serde_json::Value::Bool(true));
        }
    }

    if let Ok(new_config) = serde_json::from_value::<AppConfig>(value) {
        *config = new_config;
    }
}

/// 配置树里某条点分路径上的标量，写成环境变量会带的那串文本。
///
/// 只认标量：环境变量只能送一个词，对象与数组那类路径本来就不是 env 层能表达的，
/// 拿它们去比只会把「没法比」说成「不一样」。
fn documented_text_at(root: &serde_json::Value, path: &str) -> Option<String> {
    let mut cursor = root;
    for segment in path.split('.') {
        cursor = cursor.as_object()?.get(segment)?;
    }
    match cursor {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// env 层把哪些路径上文档的值换掉了：跑起来的是 env 送进去的那个。
///
/// 输入是写过 env 层之前记下的 `(路径, 文档的值, env 的值)`。只在文档本来有值时
/// 才算数——文档没写这条路径，env 就是它唯一的声明，没有什么被换掉；两边写着同一个
/// 词的也不算，那是同一件事的两种写法，跑起来没有差。
fn replaced_documented_paths(applied: &[(String, Option<String>, String)]) -> Vec<String> {
    let mut out: Vec<String> = applied
        .iter()
        .filter_map(|(path, documented, env_value)| match documented {
            Some(documented) if documented != env_value => Some(path.clone()),
            _ => None,
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Load configuration from a JSON file.
/// Partial configs are supported: missing fields use hard-coded defaults.
/// `${ENV_VAR}` placeholders inside string values are resolved at load time.
#[allow(dead_code)]
pub fn from_json_file<P: AsRef<std::path::Path>>(path: P) -> SFResult<AppConfig> {
    let content = std::fs::read_to_string(path)?;
    let mut file_value: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| cog_core::SFError::Config(e.to_string()))?;
    interpolate_env_vars(&mut file_value);
    let merged = merge_config_value(
        serde_json::to_value(AppConfig::default())
            .map_err(|e| cog_core::SFError::Config(e.to_string()))?,
        file_value,
    )?;
    let config: AppConfig =
        serde_json::from_value(merged).map_err(|e| cog_core::SFError::Config(e.to_string()))?;
    Ok(config)
}

fn merge_config_value(a: serde_json::Value, b: serde_json::Value) -> SFResult<serde_json::Value> {
    match (a, b) {
        (serde_json::Value::Object(mut a_map), serde_json::Value::Object(b_map)) => {
            for (k, v) in b_map {
                let entry = a_map.entry(k).or_insert(serde_json::Value::Null);
                *entry = merge_config_value(entry.take(), v)?;
            }
            Ok(serde_json::Value::Object(a_map))
        }
        // For non-object values, b overrides a (including arrays)
        (_, b) => Ok(b),
    }
}

// ---------------------------------------------------------------------------
// Environment-variable interpolation inside JSON values
// ---------------------------------------------------------------------------

/// Recursively replace `${VAR}` placeholders inside every JSON string value
/// with the corresponding environment variable.  Unset variables are left
/// as-is so the caller can spot missing values.
fn interpolate_env_vars(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => {
            *s = substitute_env_vars(s);
        }
        serde_json::Value::Object(map) => {
            for v in map.values_mut() {
                interpolate_env_vars(v);
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr.iter_mut() {
                interpolate_env_vars(v);
            }
        }
        _ => {}
    }
}

/// Replace all `${VAR}` occurrences in `input` with the value of the
/// environment variable `VAR`.  If the variable is not set the placeholder
/// is preserved unchanged.
fn substitute_env_vars(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '$' && chars.peek() == Some(&'{') {
            chars.next(); // consume '{'
            let mut var_name = String::new();
            loop {
                match chars.next() {
                    Some('}') => break,
                    Some(ch) => var_name.push(ch),
                    None => {
                        // Unclosed ${ — preserve literally and abort.
                        result.push('$');
                        result.push('{');
                        result.push_str(&var_name);
                        return result;
                    }
                }
            }
            if let Ok(val) = std::env::var(&var_name) {
                result.push_str(&val);
            } else {
                result.push_str("${");
                result.push_str(&var_name);
                result.push('}');
            }
        } else {
            result.push(c);
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Secret references: secret://env/VAR, secret://file/<path>, secret://vault/<mount/path#field>
// ---------------------------------------------------------------------------

/// 解析配置中所有 `secret://` 引用（审计 3.3）。
///
/// - `secret://env/VAR_NAME` —— 环境变量
/// - `secret://file/<abs-path>` —— 文件（K8s Secret 挂载卷）
/// - `secret://vault/<mount/path#field>` —— HashiCorp Vault KV v2（需 VAULT_ADDR/VAULT_TOKEN）
///
/// 未解析出的引用保持原样（与 `${VAR}` 行为一致），由 validate-config 暴露。
pub async fn resolve_secret_refs(config: &mut AppConfig) -> cog_core::SFResult<()> {
    let mut value =
        serde_json::to_value(&*config).map_err(|e| cog_core::SFError::Config(e.to_string()))?;
    resolve_secret_refs_value(&mut value).await?;
    *config =
        serde_json::from_value(value).map_err(|e| cog_core::SFError::Config(e.to_string()))?;
    Ok(())
}

async fn resolve_secret_refs_value(value: &mut serde_json::Value) -> cog_core::SFResult<()> {
    match value {
        serde_json::Value::String(s) => {
            if let Some(rest) = s.strip_prefix("secret://") {
                if let Some(resolved) = resolve_secret_ref(rest).await? {
                    *s = resolved;
                }
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values_mut() {
                Box::pin(resolve_secret_refs_value(v)).await?;
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr.iter_mut() {
                Box::pin(resolve_secret_refs_value(v)).await?;
            }
        }
        _ => {}
    }
    Ok(())
}

async fn resolve_secret_ref(reference: &str) -> cog_core::SFResult<Option<String>> {
    let (scheme, path) = reference.split_once('/').ok_or_else(|| {
        cog_core::SFError::Validation(format!("malformed secret reference: secret://{reference}"))
    })?;
    match scheme {
        "env" => cog_core::EnvSecretProvider.get(path).await,
        "file" => {
            // file 引用使用绝对路径：secret://file//var/run/secrets/x → /var/run/secrets/x
            let abs = format!("/{path}");
            let root = std::path::Path::new("/");
            cog_core::FileSecretProvider::new(root)
                .get(abs.trim_start_matches('/'))
                .await
        }
        "vault" => match cog_net::VaultSecretProvider::from_env()? {
            Some(provider) => provider.get(path).await,
            None => Err(cog_core::SFError::Config(
                "secret://vault reference requires VAULT_ADDR and VAULT_TOKEN".into(),
            )),
        },
        other => Err(cog_core::SFError::Validation(format!(
            "unknown secret scheme '{other}' (expected env|file|vault)"
        ))),
    }
}

#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) struct EnvGuard {
    key: String,
    old: Option<String>,
}

#[cfg(test)]
impl EnvGuard {
    pub(crate) fn set(key: &str, value: &str) -> Self {
        let old = std::env::var(key).ok();
        std::env::set_var(key, value);
        Self {
            key: key.to_string(),
            old,
        }
    }
    pub(crate) fn remove(key: &str) -> Self {
        let old = std::env::var(key).ok();
        std::env::remove_var(key);
        Self {
            key: key.to_string(),
            old,
        }
    }
}

#[cfg(test)]
impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.old {
            Some(v) => std::env::set_var(&self.key, v),
            None => std::env::remove_var(&self.key),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::repo_root;
    use std::io::Write;

    /// 跑起来的是 env 那个，文档那个没人读——进程自己知道，这条判据要它说出来。
    ///
    /// 三种情况都要分开：文档有值且不同（报）、文档没写这条路径（不报，env 是唯一
    /// 声明）、两边写着同一个词（不报，跑起来没有差）。
    #[test]
    fn the_env_layer_names_the_documented_paths_its_values_replace() {
        let applied = vec![
            (
                "providers.storage.provider".to_string(),
                Some("seaweedfs".to_string()),
                "local-fs".to_string(),
            ),
            (
                "app.log_level".to_string(),
                Some("info".to_string()),
                "info".to_string(),
            ),
            ("gateway.only_env".to_string(), None, "x".to_string()),
        ];
        assert_eq!(
            replaced_documented_paths(&applied),
            vec!["providers.storage.provider".to_string()]
        );
        assert!(replaced_documented_paths(&[]).is_empty());
    }

    /// 标量才比；对象、数组、缺键都读作「没得比」，不许当成「不一样」。
    #[test]
    fn the_documented_text_reads_scalars_and_nothing_else() {
        let doc = serde_json::json!({
            "a": {"number": 1, "flag": true, "word": "x", "block": {"nested": 1}, "list": [1]},
        });
        assert_eq!(documented_text_at(&doc, "a.number").as_deref(), Some("1"));
        assert_eq!(documented_text_at(&doc, "a.flag").as_deref(), Some("true"));
        assert_eq!(documented_text_at(&doc, "a.word").as_deref(), Some("x"));
        assert_eq!(documented_text_at(&doc, "a.block"), None);
        assert_eq!(documented_text_at(&doc, "a.list"), None);
        assert_eq!(documented_text_at(&doc, "a.missing"), None);
    }

    #[test]
    fn test_set_json_path_indexes_arrays() {
        let mut value = serde_json::json!({
            "llm_routing": {
                "backends": [
                    {"provider": "backend-a", "base_url": "https://a.example/v1"},
                    {"provider": "backend-b", "base_url": "https://b.example/v3"}
                ]
            }
        });

        cog_core::config::set_json_path(
            &mut value,
            "llm_routing.backends.0.base_url",
            "http://cogneva-security-gateway:8081/v1",
        );
        assert_eq!(
            value["llm_routing"]["backends"][0]["base_url"],
            "http://cogneva-security-gateway:8081/v1"
        );
        // 其余元素不受影响
        assert_eq!(
            value["llm_routing"]["backends"][1]["base_url"],
            "https://b.example/v3"
        );

        // 越界下标不扩容、不 panic
        cog_core::config::set_json_path(&mut value, "llm_routing.backends.5.base_url", "x");
        assert_eq!(
            value["llm_routing"]["backends"].as_array().unwrap().len(),
            2
        );

        // 对象路径语义不变
        cog_core::config::set_json_path(&mut value, "gateway.http_port", "9090");
        assert_eq!(value["gateway"]["http_port"], 9090);
    }

    #[test]
    fn test_load_without_files_uses_defaults() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _g1 = EnvGuard::set("COGNEVA_CONFIG_PATH", "/nonexistent/cogneva.json");
        let _g2 = EnvGuard::remove("COGNEVA_ENV");

        let config = load();
        assert_eq!(config.app.name, "");
        assert_eq!(config.gateway.http_port, 0);
        assert!(config.metrics.enabled);
        assert_eq!(config.supervisor.health_interval_secs, 10);
    }

    /// Provider settings live in a nested `"options"` object, and consumers read
    /// them with `options.get(...)`. Round-tripping through the merge pipeline
    /// must not lift those keys out of the object, or an endpoint such as the
    /// wiki host silently falls back to a default nobody configured.
    #[test]
    fn test_provider_options_survive_the_load_pipeline() {
        let mut tmpfile = tempfile::NamedTempFile::new().unwrap();
        let json = r#"{
            "providers": {
                "pg": { "provider": "postgres", "enabled": true,
                        "options": { "connection": "postgres://db/cogneva" } },
                "wiki": { "provider": "meilisearch", "enabled": true,
                          "options": { "host": "http://meili:7700", "index": "wiki" } }
            }
        }"#;
        tmpfile.write_all(json.as_bytes()).unwrap();

        let config = from_json_file(tmpfile.path()).unwrap();
        assert_eq!(
            config
                .providers
                .pg
                .options
                .get("connection")
                .and_then(|v| v.as_str()),
            Some("postgres://db/cogneva")
        );
        let wiki = config
            .providers
            .wiki
            .as_ref()
            .expect("wiki provider present");
        assert_eq!(
            wiki.options.get("host").and_then(|v| v.as_str()),
            Some("http://meili:7700")
        );
        assert_eq!(
            wiki.options.get("index").and_then(|v| v.as_str()),
            Some("wiki")
        );
    }

    #[test]
    fn test_from_json_file() {
        let mut tmpfile = tempfile::NamedTempFile::new().unwrap();
        let json = r#"{
            "app": { "name": "test-app", "log_level": "debug" },
            "gateway": { "http_port": 9090 },
            "supervisor": { "health_interval_secs": 20 }
        }"#;
        tmpfile.write_all(json.as_bytes()).unwrap();

        let config = from_json_file(tmpfile.path()).unwrap();
        assert_eq!(config.app.name, "test-app");
        assert_eq!(config.app.log_level, "debug");
        assert_eq!(config.gateway.http_port, 9090);
        assert_eq!(config.app.version, "");
        assert_eq!(config.supervisor.health_interval_secs, 20);
        assert_eq!(config.supervisor.quota_interval_secs, 60);
    }

    /// Every env override must name a path the config tree can hold. The
    /// loader writes through `set_json_path`, which creates intermediate
    /// objects on demand — so a mistyped segment does not fail, it writes into
    /// a parallel tree nothing reads, and the variable silently does nothing.
    /// Comparing the mapping against the serialized schema is the only place
    /// that typo can be caught.
    ///
    /// An absent leaf is tolerated only when its container cannot hold one in
    /// the default tree: an optional sub-object serialized as `null`, or a
    /// list that starts empty and is seeded by the config file. Both of those
    /// live in the shipped `cogneva.json`; the check is against the schema, so
    /// it stays independent of any one deployment's values.
    #[test]
    fn every_env_mapping_targets_a_path_the_config_can_hold() {
        let value =
            serde_json::to_value(AppConfig::default()).expect("AppConfig serializes to JSON");
        let table = default_env_mappings();
        let broken = unholdable_mappings(
            &value,
            table
                .iter()
                .map(|(env, path)| (env.as_str(), path.as_str())),
        );
        assert!(
            broken.is_empty(),
            "env mappings the config schema cannot hold: {broken:?}"
        );
        // The absent-leaf branch above must not swallow typos: a leaf the type
        // does not have is dropped by serde whichever probe is written, so it
        // stays unholdable even though its parent object is there.
        for typo in [
            "dag_executor.archive_after_sec",
            "dag_executor.no_such_knob",
            "app.name.length",
        ] {
            assert!(
                !holds_path(&value, typo),
                "{typo} is not a path the config can hold, but the check accepted it"
            );
        }
    }

    /// Sections outside the core schema, with the env names their owning crate
    /// actually reads. `apply_env_overrides` writes a deploy-map entry into a
    /// value it then deserializes back into `AppConfig`; a section that type
    /// has no field for is dropped on the way in, so the write is lost without
    /// a word. The only thing that can make such an entry real is the crate
    /// that loads that section applying the same name — so that is what the
    /// gate below asks for.
    ///
    /// The list is hand-written on purpose: a deploy entry for a section that
    /// is missing here fails the test instead of passing silently, so the
    /// failure points at the one line that has to be added.
    fn crate_owned_env_tables() -> [(&'static str, &'static [(&'static str, &'static str)]); 3] {
        [
            ("memory", cog_memory::config::MEMORY_ENV),
            ("tuning", cog_llm::config::TUNING_ENV),
            ("agent_loop", cog_agent::config::AGENT_LOOP_ENV),
        ]
    }

    /// A value the deployed file holds for `raw`, written through the loader's
    /// own setter and then read back out of the deserialized config. A path the
    /// type has no field for is created in the intermediate tree and dropped on
    /// the way in, so a write that does not come back is a knob the deployment
    /// believes it turned.
    fn write_reaches_the_config(target: &str, raw: &str) -> bool {
        let mut value =
            serde_json::to_value(AppConfig::default()).expect("AppConfig serializes to JSON");
        cog_core::config::set_json_path(&mut value, target, raw);
        serde_json::from_value::<AppConfig>(value)
            .ok()
            .and_then(|config| serde_json::to_value(config).ok())
            .map(|back| holds_path(&back, target))
            .unwrap_or(false)
    }

    /// Whether a write at `target` shows up in the default tree at all. The
    /// writer parses digits and `true`/`false` into numbers and booleans, so
    /// this checks that the path is present afterwards rather than that it
    /// holds `raw` verbatim.
    fn write_lands_in_tree(target: &str, raw: &str) -> bool {
        let mut value =
            serde_json::to_value(AppConfig::default()).expect("AppConfig serializes to JSON");
        cog_core::config::set_json_path(&mut value, target, raw);
        value_at(&value, target).is_some()
    }

    /// The value a document holds at a dot-path, if any.
    fn value_at<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
        let segments: Vec<&str> = path.split('.').collect();
        let (leaf, parents) = segments.split_last()?;
        let mut cursor = Some(value);
        for segment in parents {
            cursor = cursor.and_then(|c| match c {
                serde_json::Value::Object(map) => map.get(*segment),
                serde_json::Value::Array(arr) => {
                    segment.parse::<usize>().ok().and_then(|i| arr.get(i))
                }
                _ => None,
            });
        }
        cursor.and_then(|c| match c {
            serde_json::Value::Object(map) => map.get(*leaf),
            _ => None,
        })
    }

    /// Every config document that carries an override map, tagged for the
    /// failure message.
    ///
    /// The shipped forms come from `shipped_documents()` rather than from a
    /// path rebuilt here: what the cluster receives is the ConfigMap blob, and
    /// the chart's copy is only assumed to be the same document — a gate that
    /// reads the assumption instead of the blob checks something no pod may
    /// ever see.
    ///
    /// A sample copy at the repository root used to be read here as well, on
    /// the argument that it is the document an operator copies. It was a
    /// projection of the chart's file with no independent content, so it could
    /// only agree or drift; the operator reads the chart's file now.
    fn documents_with_an_env_map() -> Vec<(&'static str, serde_json::Value)> {
        shipped_documents()
    }

    /// A loaded config file supplies its own override map, and `apply_env_overrides`
    /// applies it together with the built-in table rather than instead of it, so a
    /// deployment reads both. Nothing else checks the document's half: a mistyped
    /// path there is a knob the deployment believes it turned.
    ///
    /// An entry qualifies if the write reaches a field of the core config, or
    /// if the crate that owns its section applies that same name to that same
    /// field. Either way the name is honored somewhere; a path nothing reads is
    /// a variable no deployment can turn, however plausible it looks in the
    /// file.
    ///
    /// The probe goes through `set_json_path` rather than comparing against the
    /// serialized schema alone: an optional field the type skips while unset is
    /// absent from the default tree yet still a field, and only the write shows
    /// the difference between that and a section the type does not have at all.
    #[test]
    fn every_deploy_env_mapping_is_honored_somewhere() {
        let schema =
            serde_json::to_value(AppConfig::default()).expect("AppConfig serializes to JSON");
        let owned = crate_owned_env_tables();
        let documents = documents_with_an_env_map();
        // Named rather than counted: a count still passes when one form drops
        // out and another takes its place, and the forms carry different maps.
        for required in ["chart", "k3s configmap"] {
            assert!(
                documents.iter().any(|(tag, _)| *tag == required),
                "the `{required}` config document is not reaching this gate, so \
                 the mappings only it carries are unchecked"
            );
        }

        let mut broken = Vec::new();
        for (file, doc) in &documents {
            let env = doc["env"].as_object().unwrap_or_else(|| {
                panic!("{file} carries no `env` map, which is the live override table")
            });
            for (key, target) in env {
                if !key.starts_with("COGNEVA_") {
                    continue;
                }
                let target = target
                    .as_str()
                    .unwrap_or_else(|| panic!("{key} maps to a non-string target: {target}"));
                let honored_by_owner = target
                    .split_once('.')
                    .map(|(section, field)| {
                        owned.iter().any(|(owner, table)| {
                            *owner == section
                                && table.iter().any(|(name, p)| name == key && *p == field)
                        })
                    })
                    .unwrap_or(false);
                let probed = value_at(doc, target).and_then(|v| match v {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    serde_json::Value::Bool(b) => Some(b.to_string()),
                    _ => None,
                });
                // The document holds no scalar here for two very different reasons:
                // the section is a `null` (`Option::None`), or the file simply does
                // not set it. A sentinel tells them apart from "nothing landed" —
                // it must not look like a number, because the writer parses digits
                // into numbers and the check reads the tree back.
                let probe = probed.clone().unwrap_or_else(|| "probe-sentinel".into());
                // The writer's own contract, checked separately from what reads the
                // value: a mapping whose write is dropped in the tree is decoration
                // however well-formed the schema looks. This has to be its own
                // conjunct because `holds_path` answers `true` for a path under a
                // `null` parent (that is exactly the case it tolerates), so it can
                // never distinguish "the type has this field" from "the write never
                // happened" — which is how three robot-URL mappings first shipped
                // writing nowhere at all.
                let landed = write_lands_in_tree(target, &probe);
                let reaches_core = holds_path(&schema, target)
                    || write_reaches_the_config(target, &probe)
                    || honored_by_owner;
                if !landed || !reaches_core {
                    broken.push(format!("{file}: {key} -> {target}"));
                }
            }
        }
        assert!(
            broken.is_empty(),
            "env mappings nothing reads — the core loader drops the write and no \
             crate applies the name: {broken:?}"
        );
    }

    /// A mapping names a setting, and nothing checked that it names one.
    ///
    /// `set_json_path` writes through whatever path it is handed, so a mapping
    /// aimed at a whole section replaces that section with a scalar — and then
    /// `apply_env_overrides` drops the entire result, because the deserialize
    /// fails inside an `if let Ok(..)` and the config in hand is left as it
    /// was. Every variable the deployment set goes away, not only the one that
    /// was wrong. `holds_path` cannot see this: it asks whether the key is
    /// there, and the leaf of `dag_executor` is a key of the serialized config
    /// either way. So the leaf is asked what it is, in both trees a mapping can
    /// point into: where the document carries a value at the target, and where
    /// the serialized config does, that value has to be a setting.
    #[test]
    fn every_env_mapping_targets_a_setting_not_a_section() {
        let schema =
            serde_json::to_value(AppConfig::default()).expect("AppConfig serializes to JSON");
        let mut checked = 0usize;
        let mut broken: Vec<String> = Vec::new();
        for (file, document) in documents_with_an_env_map() {
            let env = document["env"]
                .as_object()
                .unwrap_or_else(|| panic!("{file} carries no `env` map"));
            for (key, target) in env {
                if !key.starts_with("COGNEVA_") {
                    continue;
                }
                let target = target
                    .as_str()
                    .unwrap_or_else(|| panic!("{file}: {key} maps to a non-string target"));
                let held = value_at(&document, target).or_else(|| value_at(&schema, target));
                let Some(held) = held else {
                    continue;
                };
                checked += 1;
                if held.is_object() || held.is_array() {
                    broken.push(format!("{file}: {key} -> {target}"));
                }
            }
        }
        // A join over nothing agrees with itself: every mapping whose leaf is
        // absent from both trees is skipped above, so a reader that stops
        // finding leaves would empty this test rather than fail it.
        assert!(
            checked >= 80,
            "只读到 {checked} 条映射落在树上的值，floor 80——比较没看到东西"
        );
        assert!(
            broken.is_empty(),
            "these mappings point at a section instead of at a setting, and the write \
             replaces the section wholesale: {broken:?}"
        );
    }

    /// The document's map is joined with the built-in table, not swapped for
    /// it: the file decides *where* a name goes, never *which* names exist. The
    /// built-in table is therefore not a fallback for installations without a
    /// file — it is the floor a real installation's document supplements, and
    /// saying otherwise is what once left every name the document omitted dead.
    ///
    /// Both directions have to hold in one load. A variable only the file's map
    /// knows must reach its field; if it does not, the deploy map is decoration
    /// and the schema check above is checking the wrong table. A variable only
    /// the built-in table knows must reach its field with that same document
    /// loaded; if it does not, the manifests go on setting a name nothing reads.
    #[test]
    fn env_mappings_are_taken_from_the_loaded_file() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cogneva.json");
        std::fs::write(
            &path,
            r#"{"env": {"COGNEVA_SENTINEL_ONLY_IN_FILE": "system.strict_persistence"}}"#,
        )
        .unwrap();
        let _sentinel = EnvGuard::set("COGNEVA_SENTINEL_ONLY_IN_FILE", "true");
        // A name the built-in table knows and this document's map does not.
        let _builtin_only =
            EnvGuard::set(cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED, "false");
        let _config_path = EnvGuard::set("COGNEVA_CONFIG_PATH", &path.to_string_lossy());
        assert!(
            !default_env_mappings().contains_key("COGNEVA_SENTINEL_ONLY_IN_FILE"),
            "the sentinel must not be in the built-in table for this test to mean anything"
        );
        assert!(
            default_env_mappings().contains_key(cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED),
            "the built-in-only name must be in the built-in table for this test to mean anything"
        );

        let loaded = try_load().expect("the config file is present and valid");
        assert!(
            loaded.system.strict_persistence,
            "the file's own env map did not apply"
        );
        assert!(
            !loaded.self_evolution.executor_enabled,
            "loading a document replaced the built-in table instead of joining it: a \
             name the document omits is still a name the manifests set"
        );
    }

    /// The table is spelled more than once, and nothing joined the spellings.
    ///
    /// The built-in table and the `env` map inside the delivered document (the
    /// chart's copy and the ConfigMap blob that carries it) are hand-kept lists
    /// of the same fact. They drifted: 126 entries against 113, and a name only
    /// one copy knew did nothing in whichever mode read the other. The loader
    /// reads both now; what still cannot stand is one name meaning two places,
    /// because then where a variable writes is decided by which copy won.
    ///
    /// The floor on each copy is what keeps this from passing over an empty set:
    /// a reader that stops seeing entries makes every comparison below agree.
    #[test]
    fn the_copies_of_the_env_table_agree_on_where_a_name_goes() {
        let builtin = default_env_mappings();
        assert!(
            builtin.len() >= 100,
            "built-in table parsed {} entries, floor 100 — suspect the reader",
            builtin.len()
        );
        let documents = documents_with_an_env_map();
        let mut conflicts: Vec<String> = Vec::new();
        for (tag, document) in &documents {
            let env = document["env"]
                .as_object()
                .unwrap_or_else(|| panic!("{tag} carries no `env` map"));
            let named = env.keys().filter(|k| k.starts_with("COGNEVA_")).count();
            assert!(
                named >= 85,
                "{tag} parsed {named} COGNEVA_* entries, floor 85 — suspect the reader"
            );
            for (name, target) in env {
                let Some(target) = target.as_str() else {
                    continue;
                };
                if let Some(built_in_target) = builtin.get(name) {
                    if built_in_target != target {
                        conflicts.push(format!(
                            "{name}: built-in -> {built_in_target}, {tag} -> {target}"
                        ));
                    }
                }
            }
        }
        assert!(
            conflicts.is_empty(),
            "one variable, two config paths — which one it writes becomes luck: {conflicts:?}"
        );

        // A join over nothing always agrees. The floor here is only the guard
        // against that: it does not pin how many names the two copies share,
        // because the shared population moves whenever a dead knob is retired
        // (the count that used to sit here said 80 until one was deleted, and
        // a number that has to be re-typed after every deletion starts to look
        // like a fact). Seeing no overlap at all is what means the comparison
        // read nothing.
        let delivered = documents
            .iter()
            .find(|(tag, _)| *tag == "chart")
            .and_then(|(_, document)| document["env"].as_object())
            .unwrap_or_else(|| panic!("chart carries no `env` map"));
        let shared = builtin
            .keys()
            .filter(|name| delivered.contains_key(*name))
            .count();
        assert!(
            shared >= 1,
            "只有 {shared} 个名字同时出现在内置表与交付文档里——比较没看到东西"
        );
    }

    /// Every `COGNEVA_*` variable a shipped manifest injects has a reader.
    ///
    /// A manifest is the one place a knob can be set without the code ever
    /// hearing about it: the YAML is valid, the pod starts, and the setting
    /// applies to nothing. The name only has to be known somewhere — to one of
    /// the tables above, or spelled by production source, since some values are
    /// read straight off the environment rather than through the config tree.
    #[test]
    fn every_env_name_a_manifest_sets_is_readable_somewhere() {
        let manifests = manifest_env_names();
        assert!(
            manifests.len() >= 80,
            "read {} COGNEVA_* names out of the manifests, floor 80 — suspect the reader",
            manifests.len()
        );

        let mut known: std::collections::BTreeSet<String> =
            default_env_mappings().into_keys().collect();
        for (_, document) in documents_with_an_env_map() {
            if let Some(env) = document["env"].as_object() {
                known.extend(env.keys().cloned());
            }
        }
        let sources = production_sources_text();

        let orphaned: Vec<String> = manifests
            .into_iter()
            .filter(|name| !known.contains(name) && !spelled_in_source(&sources, name))
            .collect();
        assert!(
            orphaned.is_empty(),
            "these variables are injected into a pod and nothing reads them: {orphaned:?}"
        );
    }

    /// The env entries a manifest's text injects, read by shape.
    ///
    /// A name is injected when it opens an env entry — `- name: COGNEVA_...` —
    /// and a `value:`/`valueFrom:` follows. A name that only appears in a
    /// comment is not injected into anything, and counting it would let a
    /// genuinely stranded variable hide behind a mention.
    fn env_names_in_manifest_text(text: &str) -> std::collections::BTreeSet<String> {
        let mut names = std::collections::BTreeSet::new();
        // A name is an env entry only once the entry's value line confirms it.
        // Counting at the `- name:` line would also count an entry that has no
        // value and a name that opens some other list.
        let mut pending: Option<String> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("- name: ") {
                let name = rest.trim();
                pending = name.starts_with("COGNEVA_").then(|| name.to_string());
                continue;
            }
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(name) = pending.take() {
                if trimmed.starts_with("value:") || trimmed.starts_with("valueFrom:") {
                    names.insert(name);
                }
            }
        }
        names
    }

    /// The shape rule answers both ways, so the census above is not a loop that
    /// agrees with itself: an injected name counts, a mention in a comment does
    /// not, and a name that never gets a value does not.
    #[test]
    fn the_manifest_reader_counts_injected_names_only() {
        let text = "\
            # COGNEVA_MENTIONED_IN_A_COMMENT: nothing injects this\n\
            spec:\n\
              containers:\n\
                - name: cogneva\n\
                  env:\n\
                    - name: COGNEVA_INJECTED\n\
                      value: \"false\"\n\
                    - name: OTHER_INJECTED\n\
                      value: \"x\"\n\
                    - name: COGNEVA_NO_VALUE_FOLLOWS\n";
        let names = env_names_in_manifest_text(text);
        assert!(
            names.contains("COGNEVA_INJECTED"),
            "注入的名字没被数进来：{names:?}"
        );
        assert_eq!(names.len(), 1, "只该数到注入的那一个：{names:?}");
    }

    /// Every `COGNEVA_*` name a shipped manifest sets as a container env entry.
    fn manifest_env_names() -> std::collections::BTreeSet<String> {
        fn yaml_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    yaml_files(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        yaml_files(&deploy_file("k3s"), &mut files);
        yaml_files(&deploy_file("rendered"), &mut files);

        let mut names = std::collections::BTreeSet::new();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            names.extend(env_names_in_manifest_text(&text));
        }
        names
    }

    /// Production source of every crate, concatenated — the same set of files a
    /// reader of the environment could spell a name in.
    fn production_sources_text() -> String {
        fn walk(dir: &std::path::Path, out: &mut String) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        out.push_str(&text);
                        out.push('\n');
                    }
                }
            }
        }
        let mut out = String::new();
        let crates = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../");
        let Ok(entries) = std::fs::read_dir(&crates) else {
            panic!(
                "read {}: the source census cannot see the crates",
                crates.display()
            );
        };
        for entry in entries.flatten() {
            let src = entry.path().join("src");
            if src.is_dir() {
                walk(&src, &mut out);
            }
        }
        assert!(
            out.len() > 100_000,
            "the source census read {} bytes — suspect the reader",
            out.len()
        );
        out
    }

    /// Whether `name` occurs in `text` as a whole word.
    fn spelled_in_source(text: &str, name: &str) -> bool {
        text.match_indices(name).any(|(start, _)| {
            let bounded = |c: Option<char>| {
                c.map(|c| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(true)
            };
            let before = text[..start].chars().next_back();
            let after = text[start + name.len()..].chars().next();
            bounded(before) && bounded(after)
        })
    }

    /// The deploy config is hand-edited JSON shipped in two forms: the chart's
    /// copy and the ConfigMap blob the in-cluster consumer applies. Nothing
    /// else in the pipeline parses them until a pod reads the file at startup,
    /// where a stray comma is a crash-loop rather than a build failure. Both
    /// are parsed here so the syntax has a gate that runs before deploy.
    ///
    /// Parsing is not the whole of it: `{}` parses. A document that loses its
    /// body — an emptied file, a block read under one indicator and not the
    /// others, a reader that stops at the first line — would pass a parse gate
    /// and then make every comparison against it agree, because two empty trees
    /// are equal and hold no mapping left to check. So each carrier is also
    /// required to still carry the config it is a carrier of: its sections, and
    /// the override table a deployment reads out of it.
    #[test]
    fn shipped_deploy_configs_parse_as_json() {
        let chart_path = repo_root().join("config/cogneva.json");
        let chart_raw = std::fs::read_to_string(&chart_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", chart_path.display()));
        let chart: serde_json::Value = serde_json::from_str(&chart_raw)
            .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", chart_path.display()));
        assert_document_carries_a_config(&chart, &chart_path.display().to_string());

        let baseline_path =
            crate::checkout::rendered_root().join("k3s-single/10-configmap-cogneva-json.yaml");
        let baseline_raw = std::fs::read_to_string(&baseline_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", baseline_path.display()));
        let embedded = configmap_block_scalar(&baseline_raw, "cogneva.json").unwrap_or_else(|| {
            panic!(
                "{} carries no `cogneva.json: |` block",
                baseline_path.display()
            )
        });
        let baseline: serde_json::Value = serde_json::from_str(&embedded).unwrap_or_else(|e| {
            panic!(
                "the JSON block in {} is not valid: {e}",
                baseline_path.display()
            )
        });
        assert_document_carries_a_config(&baseline, &baseline_path.display().to_string());
    }

    /// The body a parsed carrier has to have: the sections a config document
    /// has, and the override table its deployments read. A floor, not a count —
    /// a section added to the document is not this gate's business, a document
    /// that arrives empty is.
    fn assert_document_carries_a_config(document: &serde_json::Value, label: &str) {
        let sections = document
            .as_object()
            .unwrap_or_else(|| panic!("{label} is not a JSON object"))
            .len();
        assert!(
            sections >= 20,
            "{label}: {sections} top-level sections, floor 20 — a document this empty parses \
             and then agrees with every comparison made against it"
        );
        let entries = document["env"]
            .as_object()
            .unwrap_or_else(|| panic!("{label} carries no `env` override table"))
            .keys()
            .filter(|name| name.starts_with("COGNEVA_"))
            .count();
        assert!(
            entries >= 85,
            "{label}: {entries} COGNEVA_* override entries, floor 85 — the map nothing reads \
             is the one this gate is here for"
        );
    }

    /// The two carriers have to be one document, and nothing compared them.
    ///
    /// `config/cogneva.json` travels through Helm; the blob
    /// inside the rendered `cogneva-json` ConfigMap travels through the rendered
    /// tree the in-cluster deployer applies. Every gate that reads both checks
    /// what each document says about *itself* — this section has a disposition,
    /// this mapping is honored, that key parses — so a section edited in one and
    /// not the other passes all of them. The apply-path clusters then keep running
    /// the older document, and "this knob is set" reads exactly like "this knob is
    /// set on the other topology".
    ///
    /// They are equal today, apart from the leaves the chart projects at render
    /// time -- a value the source document cannot spell, such as an executor
    /// address with one entry per replica. Those are registered once, in the
    /// chart, and the difference is required to be exactly them: an
    /// unregistered difference is a copy that has drifted, and a registered one
    /// the chart no longer produces is a registration that has stopped meaning
    /// anything. What was missing before was anything that said either.
    #[test]
    fn the_two_shipped_config_documents_are_one_document() {
        let docs = shipped_documents();
        let chart = docs
            .iter()
            .find(|(tag, _)| *tag == "chart")
            .map(|(_, doc)| doc)
            .expect("shipped_documents() lost the chart document");
        let baseline = docs
            .iter()
            .find(|(tag, _)| *tag == "k3s configmap")
            .map(|(_, doc)| doc)
            .expect("shipped_documents() lost the k3s configmap document");
        let sections = chart
            .as_object()
            .expect("the chart document is not a JSON object")
            .len();
        assert!(
            sections >= 20,
            "the chart document has only {sections} top-level sections — two documents this \
             empty compare equal and prove nothing"
        );

        let mut diffs = Vec::new();
        json_differences(chart, baseline, "", &mut diffs);
        // 差值必须**正好**落在登记过的投影路径上：多一条是抄歪了，少一条是登记
        // 成了一句空话（chart 不再改写它，判据却还以为这里可以不同）。两侧都判，
        // 因为「只判一侧」的写法里，登记表变成一张谁都可以往上加的免死金牌。
        let registered: Vec<String> = cog_core::config_sections::projected_config_paths()
            .iter()
            .map(|path| format!(".{}", path.join(".")))
            .collect();
        assert!(
            !registered.is_empty(),
            "no projection path is registered, so this test's exemption list is empty; \
             the comparison below would then be the plain equality it always was -- \
             and the first chart projection would make it red without saying why"
        );
        let path_of = |diff: &String| -> String {
            diff.split_once(": ")
                .map_or_else(|| diff.clone(), |(p, _)| p.to_string())
        };
        let unregistered: Vec<&String> = diffs
            .iter()
            .filter(|diff| !registered.iter().any(|r| r == &path_of(diff)))
            .collect();
        let stale: Vec<&String> = registered
            .iter()
            .filter(|r| !diffs.iter().any(|diff| path_of(diff) == **r))
            .collect();
        assert!(
            unregistered.is_empty() && stale.is_empty(),
            "the chart document and the ConfigMap blob are not the same document \
             (chart -> k3s configmap) outside the registered projections.\n\
             {} difference(s) nobody registered: {unregistered:#?}\n\
             {} registration(s) chart no longer projects: {stale:#?}\n\
             这两个文件是同一份文档的两个载体：抄歪一节，apply 路径的集群就继续跑旧的\
             那一节，而「这一项配了」与「只在另一套拓扑上配了」在读数上分不开。\
             登记表在 cog_core::config_sections::PROJECTED_CONFIG_PATHS，渲染器在渲染时\
             真的改写了哪几片叶子，就只登记哪几片",
            unregistered.len(),
            stale.len()
        );
    }

    /// Every leaf where two JSON trees disagree, rendered as `path: left vs right`.
    fn json_differences(
        left: &serde_json::Value,
        right: &serde_json::Value,
        path: &str,
        out: &mut Vec<String>,
    ) {
        use serde_json::Value;
        match (left, right) {
            (Value::Object(a), Value::Object(b)) => {
                for (key, value) in a {
                    let child = format!("{path}.{key}");
                    match b.get(key) {
                        Some(other) => json_differences(value, other, &child, out),
                        None => out.push(format!("{child}: only in the chart document")),
                    }
                }
                for key in b.keys() {
                    if !a.contains_key(key) {
                        out.push(format!("{path}.{key}: only in the k3s configmap"));
                    }
                }
            }
            (Value::Array(a), Value::Array(b)) => {
                if a.len() != b.len() {
                    out.push(format!("{path}: length {} vs {}", a.len(), b.len()));
                }
                for (index, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                    json_differences(x, y, &format!("{path}[{index}]"), out);
                }
            }
            _ if left != right => out.push(format!("{path}: {left} vs {right}")),
            _ => {}
        }
    }

    /// Both shipped forms of the deploy config, parsed. Kept in one place so a
    /// gate that must hold for what the cluster receives reads the blob rather
    /// than assuming the chart's copy is the same document.
    fn shipped_documents() -> Vec<(&'static str, serde_json::Value)> {
        let chart_path = repo_root().join("config/cogneva.json");
        let chart_raw = std::fs::read_to_string(&chart_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", chart_path.display()));
        let chart: serde_json::Value = serde_json::from_str(&chart_raw)
            .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", chart_path.display()));

        let baseline_path =
            crate::checkout::rendered_root().join("k3s-single/10-configmap-cogneva-json.yaml");
        let baseline_raw = std::fs::read_to_string(&baseline_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", baseline_path.display()));
        let embedded = configmap_block_scalar(&baseline_raw, "cogneva.json").unwrap_or_else(|| {
            panic!(
                "{} carries no `cogneva.json: |` block",
                baseline_path.display()
            )
        });
        let baseline: serde_json::Value = serde_json::from_str(&embedded).unwrap_or_else(|e| {
            panic!(
                "the JSON block in {} is not valid: {e}",
                baseline_path.display()
            )
        });

        vec![("chart", chart), ("k3s configmap", baseline)]
    }

    /// Every top-level section of the shipped document carries a disposition.
    ///
    /// The reload path applies a hand-written list of sections and says nothing
    /// about the rest, so a section arriving without a disposition is one whose
    /// changes nobody has decided how to deliver: the file moves, the process
    /// keeps the copy it read, and the only report is the one nobody wrote. A
    /// delivered alert rule set stayed inert that way. Both shipped forms are
    /// checked, because a disposition can be true of the chart and false of the
    /// blob the cluster applies.
    #[test]
    fn every_shipped_config_section_has_a_reload_disposition() {
        for (label, doc) in shipped_documents() {
            let unclassified = cog_core::config_sections::unclassified_sections(&doc);
            assert!(
                unclassified.is_empty(),
                "{label}: sections with no reload disposition: {unclassified:?}\n\
                 add them to cog_core::config_sections::CONFIG_SECTIONS with the effect \
                 they actually have (ConfigEffect::HotReloaded only when every field the \
                 running process reads from the section is re-applied on reload) and a \
                 note saying who reads it"
            );
            let missing = cog_core::config_sections::sections_missing_from_document(&doc);
            assert!(
                missing.is_empty(),
                "{label}: dispositions for sections the document no longer has: {missing:?}\n\
                 a stale entry claims a section nobody delivers, and it hides the next gap"
            );
        }
    }

    /// Env mappings whose JSON path the serialized config cannot hold. The
    /// loader writes through `set_json_path`, which creates intermediate
    /// objects on demand — so a mistyped segment does not fail, it writes into
    /// a parallel tree nothing reads, and the variable silently does nothing.
    /// Comparing the mapping against the schema is the only place that typo can
    /// be caught.
    ///
    /// An absent leaf is tolerated only when its container cannot hold one in
    /// the default tree: an optional sub-object serialized as `null`, or a list
    /// that starts empty and is seeded by the config file.
    fn unholdable_mappings<'a>(
        schema: &serde_json::Value,
        mappings: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Vec<String> {
        let mut broken = Vec::new();
        for (env_key, path) in mappings {
            if !holds_path(schema, path) {
                broken.push(format!("{env_key} -> {path}"));
            }
        }
        broken
    }

    /// Does this JSON tree have the given dot-path? Absent leaves are tolerated
    /// where the container cannot carry one: a sub-object serialized as `null`,
    /// or a list the config file seeds.
    fn holds_path(value: &serde_json::Value, path: &str) -> bool {
        let segments: Vec<&str> = path.split('.').collect();
        let (leaf, parents) = match segments.split_last() {
            Some(pair) => pair,
            None => return false,
        };
        let mut cursor = Some(value);
        for segment in parents {
            cursor = cursor.and_then(|c| match c {
                serde_json::Value::Object(map) => map.get(*segment),
                serde_json::Value::Array(arr) => {
                    segment.parse::<usize>().ok().and_then(|i| arr.get(i))
                }
                _ => None,
            });
        }
        match cursor {
            Some(serde_json::Value::Null) => true,
            Some(serde_json::Value::Array(arr)) if arr.is_empty() => true,
            Some(serde_json::Value::Object(map)) => {
                map.contains_key(*leaf) || the_type_refuses_a_probe_at(value, path)
            }
            _ => false,
        }
    }

    /// A leaf missing from the default tree is either a typo or a leaf the
    /// serializer omitted because its value equals its code default
    /// (`skip_serializing_if`). The tree cannot tell them apart, so the type is
    /// asked directly: write a probe into the path and deserialize. A real leaf
    /// refuses a probe of the wrong shape; a segment the schema does not have is
    /// *dropped silently* by serde (there is no `deny_unknown_fields`), so a typo
    /// refuses neither probe and stays red. Two shapes, because a leaf typed as a
    /// string accepts the string probe and one typed as a map accepts the object.
    fn the_type_refuses_a_probe_at(schema: &serde_json::Value, path: &str) -> bool {
        let probes = [
            serde_json::json!("__probe__"),
            serde_json::json!({ "__probe__": 0 }),
        ];
        probes.iter().any(|probe| {
            let mut document = schema.clone();
            write_path(&mut document, path, probe.clone());
            serde_json::from_value::<AppConfig>(document).is_err()
        })
    }

    /// Writes `value` at the dot-path whose parents are already known to be
    /// objects in `document` (the caller resolved that chain first).
    fn write_path(document: &mut serde_json::Value, path: &str, value: serde_json::Value) {
        let segments: Vec<&str> = path.split('.').collect();
        let (leaf, parents) = match segments.split_last() {
            Some(pair) => pair,
            None => return,
        };
        let mut cursor = document;
        for segment in parents {
            cursor = match cursor {
                serde_json::Value::Object(map) => match map.get_mut(*segment) {
                    Some(next) => next,
                    None => return,
                },
                _ => return,
            };
        }
        if let serde_json::Value::Object(map) = cursor {
            map.insert((*leaf).to_string(), value);
        }
    }

    fn deploy_file(relative: &str) -> std::path::PathBuf {
        repo_root().join("deploy").join(relative)
    }

    /// Content of a literal YAML block scalar, keyed by its `data` entry name.
    /// The block's indentation is syntax, not content, so it is stripped at the
    /// header's depth rather than guessed at.
    ///
    /// The header is the key plus a literal scalar indicator, and YAML states
    /// three of them: `|`, `|-` and `|+`. They differ only in the trailing
    /// newline the block keeps, which JSON does not read -- so all three name
    /// the same content. Matching one spelling reads the other two as "no
    /// block at all": the generated baseline carries whichever indicator its
    /// renderer emits, and a hand-fix that changes the artifact is undone by
    /// the next render, so the reader has to accept the form the generator
    /// writes rather than the one a previous edit left behind.
    fn configmap_block_scalar(manifest: &str, key: &str) -> Option<String> {
        let header = format!("{key}: |");
        let mut lines = manifest.lines();
        let (depth, strip_final_newline) = loop {
            let line = lines.next()?;
            let trimmed = line.trim();
            let Some(indicator) = trimmed.strip_prefix(&header) else {
                continue;
            };
            let strip = match indicator {
                "" | "+" => false,
                "-" => true,
                _ => continue,
            };
            break (line.len() - line.trim_start().len(), strip);
        };
        let mut block = String::new();
        for line in lines {
            if line.trim().is_empty() {
                block.push('\n');
                continue;
            }
            if line.len() - line.trim_start().len() <= depth {
                break;
            }
            block.push_str(&line[depth..]);
            block.push('\n');
        }
        if strip_final_newline {
            block.pop();
        }
        Some(block)
    }

    #[test]
    fn a_literal_block_is_read_under_every_indicator_yaml_states() {
        let manifest = |indicator: &str| {
            format!(
                "apiVersion: v1\nkind: ConfigMap\ndata:\n  cogneva.json: |{indicator}\n    {{\"a\":1}}\n  other: x\n"
            )
        };
        for indicator in ["", "-", "+"] {
            let block = configmap_block_scalar(&manifest(indicator), "cogneva.json")
                .unwrap_or_else(|| panic!("indicator |{indicator} names the same block"));
            assert_eq!(block.trim(), "{\"a\":1}", "indicator |{indicator}");
        }
        // The indicator is the only thing that separates them: `-` strips the
        // final newline, the other two keep it.
        assert!(configmap_block_scalar(&manifest(""), "cogneva.json")
            .unwrap()
            .ends_with('\n'));
        assert!(!configmap_block_scalar(&manifest("-"), "cogneva.json")
            .unwrap()
            .ends_with('\n'));
        // A folded scalar is not a literal block: its line breaks are folded
        // into spaces, so reading it as JSON would be reading a different
        // document and failing afterwards for a reason that names JSON.
        assert_eq!(
            configmap_block_scalar("data:\n  cogneva.json: >\n    x\n", "cogneva.json"),
            None
        );
    }

    #[test]
    fn test_load_with_base_file() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let base_path = dir.path().join("cogneva.json");
        let mut file = std::fs::File::create(&base_path).unwrap();
        file.write_all(
            br#"{
                "app": { "name": "from-file", "log_level": "warn" },
                "gateway": { "http_port": 7777 }
            }"#,
        )
        .unwrap();

        let _g1 = EnvGuard::set("COGNEVA_CONFIG_PATH", base_path.to_str().unwrap());
        let _g2 = EnvGuard::remove("COGNEVA_ENV");

        let config = load();
        assert_eq!(config.app.name, "from-file");
        assert_eq!(config.app.log_level, "warn");
        assert_eq!(config.gateway.http_port, 7777);
        assert_eq!(config.gateway.ws_port, 0);
    }

    #[test]
    fn test_load_env_file_overrides_base() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let base_path = dir.path().join("cogneva.json");
        let env_path = dir.path().join("cogneva.staging.json");

        std::fs::write(
            &base_path,
            br#"{ "app": { "name": "base-app" }, "gateway": { "http_port": 1111 } }"#,
        )
        .unwrap();
        std::fs::write(
            &env_path,
            br#"{ "app": { "name": "staging-app" }, "gateway": { "ws_port": 2222 } }"#,
        )
        .unwrap();

        let _g1 = EnvGuard::set("COGNEVA_CONFIG_PATH", base_path.to_str().unwrap());
        let _g2 = EnvGuard::set("COGNEVA_ENV", "staging");

        let config = load();
        assert_eq!(config.app.name, "staging-app");
        assert_eq!(config.gateway.ws_port, 2222);
        assert_eq!(config.gateway.http_port, 1111);
    }

    #[test]
    fn test_load_env_vars_override_files() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let base_path = dir.path().join("cogneva.json");
        std::fs::write(
            &base_path,
            br#"{ "app": { "name": "file-app", "log_level": "error" } }"#,
        )
        .unwrap();

        let _g1 = EnvGuard::set("COGNEVA_CONFIG_PATH", base_path.to_str().unwrap());
        let _g2 = EnvGuard::set(cog_core::env::APP_NAME, "env-app");
        let _g3 = EnvGuard::remove("COGNEVA_ENV");

        let config = load();
        assert_eq!(config.app.name, "env-app");
        assert_eq!(config.app.log_level, "error");
    }

    #[test]
    fn test_business_config_from_json() {
        let mut tmpfile = tempfile::NamedTempFile::new().unwrap();
        let json = r#"{
            "metrics": { "enabled": false, "sample_max_rows": 12345 },
            "supervisor": {
                "health_interval_secs": 5,
                "health_checker": { "suspect_after_secs": 10 }
            },
            "hook_engine": { "dedup_window_secs": 2, "default_rate_limit": { "burst": 50, "per_second": 25 } }
        }"#;
        tmpfile.write_all(json.as_bytes()).unwrap();

        let config = from_json_file(tmpfile.path()).unwrap();
        assert!(!config.metrics.enabled);
        assert_eq!(config.metrics.sample_max_rows, 12345);
        assert_eq!(config.supervisor.health_interval_secs, 5);
        assert_eq!(config.supervisor.health_checker.suspect_after_secs, 10);
        assert_eq!(config.hook_engine.dedup_window_secs, 2);
        let limit = config
            .hook_engine
            .default_rate_limit
            .clone()
            .expect("declared");
        assert_eq!(limit.burst, 50);
        assert_eq!(limit.per_second, 25);
    }

    #[test]
    fn test_supervisor_config_conversion() {
        let cfg = cog_core::SupervisorConfig {
            health_interval_secs: 7,
            quota_interval_secs: 70,
            rebalance_interval_secs: 350,
            event_window_secs: 35,
            broadcast_capacity: 512,
            quota_threshold: 2000,
            health_checker: cog_core::HealthCheckerConfig {
                suspect_after_secs: 20,
                dead_after_secs: 90,
                stuck_after_secs: 900,
            },
            task_rebalancer: cog_core::TaskRebalancerConfig {
                max_tasks_per_agent: 8,
                max_assignments_per_pass: 64,
            },
            behavior_history_max: 20,
            heartbeat_history_max: 1000,
            alert_history_max: 10000,
            control_plane_interval_secs: 30,
            control_plane_url: None,
        };
        let business = cog_supervisor::SupervisorConfig::from_core(
            cfg,
            cog_core::config::AGENT_HEARTBEAT_INTERVAL_SECS,
        );
        assert_eq!(business.health_interval, std::time::Duration::from_secs(7));
        assert_eq!(business.broadcast_capacity, 512);
        assert_eq!(business.quota_threshold, 2000);
    }

    #[test]
    fn test_hook_engine_config_conversion() {
        let cfg = cog_core::HookEngineConfig {
            dedup_window_secs: 3,
            default_rate_limit: Some(cog_core::RateLimitConfig {
                burst: 200,
                per_second: 200,
            }),
            hook_timeout_secs: 30,
        };
        let business: cog_agent::HookEngineConfig = cfg.into();
        assert_eq!(business.dedup_window, std::time::Duration::from_secs(3));
        assert_eq!(business.default_rate_limit.unwrap().burst, 200);
    }

    #[test]
    fn test_agent_loop_config_conversion() {
        let cfg = cog_agent::AgentLoopConfig {
            agent_id: "agent-42".into(),
            role: "generator".into(),
            max_iterations: Some(7),
            // 评估器预算只服务 cog-agent 自己的 eval runtime，没有 RuntimeConfig 对应字段，
            // 所以下面只断言 max_iterations。
            eval_max_iterations: Some(5),
            skill_cache_ttl_secs: 30,
            think_stall_timeout_secs: 240,
            memory_api_base: None,
            // Only the fields that map onto RuntimeConfig are asserted below;
            // these are carried to complete the literal.
            external_archive_threshold_chars: 8192,
            web_search_base: None,
            web_search_fallback_base: None,
            web_fetch_base: None,
        };
        let business: cog_core::RuntimeConfig = cfg.into();
        assert_eq!(business.agent_id, "agent-42");
        assert_eq!(business.role, "generator");
        assert_eq!(business.max_iterations, 7);
        assert_eq!(
            business.context_window_size, None,
            "窗口没有配置来源：文档里那一格删掉了，起点只能是读数"
        );
    }

    #[test]
    fn test_substitute_env_vars() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _g1 = EnvGuard::set("TEST_DB_USER", "alice");
        let _g2 = EnvGuard::set("TEST_DB_PASS", "secret123");

        assert_eq!(
            substitute_env_vars("postgres://${TEST_DB_USER}:${TEST_DB_PASS}@localhost/db"),
            "postgres://alice:secret123@localhost/db"
        );
        assert_eq!(
            substitute_env_vars("single-${TEST_DB_USER}-value"),
            "single-alice-value"
        );
        assert_eq!(substitute_env_vars("no placeholder"), "no placeholder");
        // Unset variable is preserved unchanged
        assert_eq!(
            substitute_env_vars("${TEST_NONEXISTENT_VAR}"),
            "${TEST_NONEXISTENT_VAR}"
        );
    }

    #[test]
    fn test_json_env_interpolation() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _g1 = EnvGuard::set("TEST_APP_NAME", "interpolated-app");

        let mut tmpfile = tempfile::NamedTempFile::new().unwrap();
        let json = r#"{ "app": { "name": "${TEST_APP_NAME}", "log_level": "info", "data_dir": "/tmp", "app_dir": "/tmp" } }"#;
        tmpfile.write_all(json.as_bytes()).unwrap();

        let config = from_json_file(tmpfile.path()).unwrap();
        assert_eq!(config.app.name, "interpolated-app");
    }

    #[tokio::test]
    async fn test_resolve_secret_ref_env() {
        let _g1 = {
            let _lock = ENV_LOCK.lock().unwrap();
            EnvGuard::set("TEST_SECRET_API_KEY", "resolved-key-123")
        };

        let mut config = AppConfig::default();
        config.core.dag_executor.redis_url = "secret://env/TEST_SECRET_API_KEY".into();
        resolve_secret_refs(&mut config).await.unwrap();
        assert_eq!(config.core.dag_executor.redis_url, "resolved-key-123");
    }

    #[tokio::test]
    async fn test_resolve_secret_ref_file() {
        let mut tmpfile = tempfile::NamedTempFile::new().unwrap();
        tmpfile.write_all(b"file-secret-456\n").unwrap();

        let mut config = AppConfig::default();
        config.core.dag_executor.redis_url = format!("secret://file/{}", tmpfile.path().display());
        resolve_secret_refs(&mut config).await.unwrap();
        assert_eq!(config.core.dag_executor.redis_url, "file-secret-456");
    }

    #[tokio::test]
    async fn test_resolve_secret_ref_unresolved_stays() {
        let _g1 = {
            let _lock = ENV_LOCK.lock().unwrap();
            EnvGuard::remove("DEFINITELY_MISSING_SECRET")
        };

        let mut config = AppConfig::default();
        config.core.dag_executor.redis_url = "secret://env/DEFINITELY_MISSING_SECRET".into();
        resolve_secret_refs(&mut config).await.unwrap();
        assert_eq!(
            config.core.dag_executor.redis_url,
            "secret://env/DEFINITELY_MISSING_SECRET"
        );
    }

    #[tokio::test]
    async fn test_resolve_secret_ref_vault_without_env_errors() {
        let (_g1, _g2) = {
            let _lock = ENV_LOCK.lock().unwrap();
            (
                EnvGuard::remove("VAULT_ADDR"),
                EnvGuard::remove("VAULT_TOKEN"),
            )
        };

        let err = resolve_secret_ref("vault/secret/data/llm#api_key")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("VAULT_ADDR"));
    }
    #[test]
    fn test_demo_login_env_override() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::set("COGNEVA_DEMO_LOGIN_ENABLED", "true");
        let config = from_env();
        assert!(config.gateway.demo_login_enabled);
    }

    /// The main app pod runs as a control plane: it keeps
    /// `self_evolution.enabled` true (so it still publishes the admin API and
    /// runs the cluster-side GitOps puller) but sets EXECUTOR_ENABLED=false to
    /// stop spawning change-execution loops. That override must survive the env
    /// layer — otherwise the main app keeps running an evolution cycle every
    /// poll and races the dedicated evolution worker over the shared instance
    /// fingerprint, bare repo, and workspace worktrees (the "missing but
    /// already registered worktree" failure that never lands a change).
    #[test]
    fn test_self_evolution_executor_enabled_env_override() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _g_enabled = EnvGuard::set("COGNEVA_SELF_EVOLUTION_ENABLED", "true");
        let _g_exec = EnvGuard::set(cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED, "false");
        let config = from_env();
        assert!(
            config.self_evolution.enabled,
            "control plane stays mounted: enabled must remain true"
        );
        assert!(
            !config.self_evolution.executor_enabled,
            "EXECUTOR_ENABLED=false must reach self_evolution.executor_enabled"
        );
    }

    /// A name only the built-in table knows still applies when the document
    /// carries a table of its own.
    ///
    /// The test above passes either way: the default config has an empty `env`
    /// map, so the built-in table is read through the fallback branch. A real
    /// install ships a `cogneva.json` whose map is not empty, and that map is the
    /// only one that used to be read — every name it did not list was dead while
    /// the manifest went on setting it. This builds the map a deployment has
    /// (non-empty, listing an unrelated name and no others) and asks the same
    /// question: the control-plane override has to land.
    #[test]
    fn test_a_name_only_the_builtin_table_knows_still_applies() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _g = EnvGuard::set(cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED, "false");
        let mut config = AppConfig::default();
        config.core.env.clear();
        config
            .core
            .env
            .insert(cog_core::env::APP_NAME.into(), "app.name".into());
        apply_env_overrides(&mut config);
        assert!(
            !config.self_evolution.executor_enabled,
            "the document's table lacking a name must not make that name dead: \
             EXECUTOR_ENABLED=false has to reach self_evolution.executor_enabled"
        );
    }

    /// With no env override the executor stays on, so a single-binary / non-K8s
    /// host keeps evolving with zero extra wiring.
    #[test]
    fn test_self_evolution_executor_enabled_defaults_true() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _g = EnvGuard::remove(cog_core::env::ENV_SELF_EVOLUTION_EXECUTOR_ENABLED);
        let config = from_env();
        assert!(config.self_evolution.executor_enabled);
    }

    /// A config file that exists but is not valid JSON is a reportable failure,
    /// not an empty layer: `load()` used to swallow it and hand back defaults.
    #[test]
    fn test_try_load_reports_a_present_but_unparsable_file() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cogneva.json");
        // The exact state a truncate-then-write leaves behind on a modify event.
        std::fs::File::create(&path).unwrap();
        let _g = EnvGuard::set("COGNEVA_CONFIG_PATH", &path.to_string_lossy());

        let err = try_load().expect_err("an unparsable config must not load as Ok");
        let msg = err.to_string();
        assert!(
            msg.contains("not valid JSON"),
            "the error must name the cause, got: {msg}"
        );
        assert!(
            msg.contains("cogneva.json"),
            "the error must name the file, got: {msg}"
        );
    }

    /// An absent file is the normal state of an optional layer, not a failure.
    #[test]
    fn test_try_load_treats_an_absent_file_as_no_layer() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("does-not-exist.json");
        let _g = EnvGuard::set("COGNEVA_CONFIG_PATH", &path.to_string_lossy());

        let config = try_load().expect("an absent config file is not an error");
        // Layer 0 defaults still stand.
        assert_eq!(config.app.name, AppConfig::default().app.name);
    }

    /// The boot-time entry point keeps its old contract: unusable file, still
    /// returns a usable config, env overrides still applied.
    #[test]
    fn test_load_falls_back_to_defaults_and_still_applies_env() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cogneva.json");
        std::fs::write(&path, b"{ this is not json").unwrap();
        let _g = EnvGuard::set("COGNEVA_CONFIG_PATH", &path.to_string_lossy());
        let _g2 = EnvGuard::set(cog_core::env::APP_NAME, "from-env");

        let config = load();
        assert_eq!(
            config.app.name, "from-env",
            "env is the last-resort surface and must survive an unusable file"
        );
    }
}
