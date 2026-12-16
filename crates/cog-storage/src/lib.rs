//! Cogneva unified storage layer.
//! Implements all storage backend traits defined in `cog-core::storage`.
//! Backend selection is controlled via Cargo features and runtime config.
//! ## Module map
//! | Module | Backends | Features |
//! |--------|----------|----------|
//! | `postgres` | PostgreSQL state / checkpoint / metrics / observability / raw log | `postgres` |
//! | `redis` | Redis state / registry / trace store (hot) | `redis` |
//! | `qdrant` | Qdrant vector backend | `qdrant` |
//! | `s3` | S3 / SeaweedFS object + trace store (cold) | `s3` |
//! | `mem` | In-memory implementations for testing | `mem` |
//! | `migrate` | SQL migration runner (`cog-migrate` binary) | always |

#[cfg(feature = "postgres")]
pub mod postgres;
#[cfg(feature = "qdrant")]
pub mod qdrant;
#[cfg(feature = "redis")]
pub mod redis;

#[cfg(feature = "qdrant")]
pub use qdrant::QdrantVectorBackend;
pub mod audit_stream;
pub mod backends;
pub(crate) mod consumer_lag;
pub mod datasets;
pub mod dlq;
pub use datasets::ObjectDatasetStore;
// 这些类型的家已经搬到 `cog_core` 的契约面；这里重导出是给本 crate 内部与既有
// 调用点的短路径，不再是定义点。
pub use cog_core::contract::dataset::{
    DatasetCheck, DatasetEntry, DatasetOutcome, DatasetStore, DatasetVerification, DatasetWrite,
};
pub mod append_pressure;
pub mod append_pressure_watch;
pub mod etcd;
pub mod event_filter;
pub mod event_stream_census;
pub mod inbox_orphan_readings;
pub mod inbox_retirement;
pub mod legacy_object_tree;
pub mod local_outbox;
pub mod pool_readings;
pub mod pools;
pub mod projection_readers;
pub mod raw;
#[cfg(feature = "s3")]
pub mod s3;
pub mod swap_stage;
pub mod table_shapes;
pub mod tier;
pub mod wal;

pub mod checkpoint_cap;
pub mod db_surface;
#[cfg(feature = "livekit")]
pub mod media;
#[cfg(feature = "meilisearch")]
pub mod meilisearch;
#[cfg(feature = "mem")]
pub mod mem;
pub mod metrics_retirement;
pub mod metrics_sample_cap;
pub mod migrate;
pub mod observability_event_cap;
pub mod owner_lease;
pub mod partition_maintainer;
pub mod relation_bytes;
pub mod relation_rows;
pub mod schema_ddl;
pub mod task_event_retention;

// ─── Crate-level re-exports (backward-compatible with old `cog-db` usage) ───

#[cfg(feature = "mem")]
pub use mem::{
    MemoryMetricsBackend, MemoryObjectBackend, MemoryObservabilityGateway, MemoryRawLogIndexStore,
    MemorySnapshotStore, MemoryStateBackend, MemoryTraceStore, MemoryVectorBackend,
};

#[cfg(feature = "postgres")]
pub use postgres::body_store::PostgresBodyStore;
pub use postgres::doc_sync_store::{
    design_doc_status_view, design_docs_allow_completion, design_docs_allow_completion_with_result,
    doc_ref_state, doc_sync_state, rebuild_doc_sync_projections, record_doc_sync,
    validate_doc_sync_fact, DocConflict, DocProjection, DocRefState, DocSyncState, DocWriteback,
    PgDesignDocStatusReader,
};
pub use postgres::llm_call_events::LlmCallEventStore;
pub use postgres::relay_outbox;
pub use postgres::round_events::RoundEventStore;
pub use postgres::tool_call_events::ToolCallEventStore;
pub use postgres::{
    gauge_latest_sql, sha256_of, venue_tasks_sql, AgentMessage, AgentMessageStore, ChatAttachment,
    ChatAttachmentInfo, ChatToolCall, ChatToolCallStatus, ChatTurn, ChatTurnRecord, ChatTurnRole,
    ChatTurnStore, DatasetCatalog, HookArchiveRow, NewAgentMessage, NewDataset,
    PostgresAgentMessageStore, PostgresAttemptJournal, PostgresAuditRecorder,
    PostgresBackupRunStore, PostgresChangeLedgerStore, PostgresChatTurnStore,
    PostgresDatasetCatalog, PostgresDecisionStatsStore, PostgresGovernanceStore,
    PostgresHookArchive, PostgresMetricsBackend, PostgresNotificationStore,
    PostgresObservabilityGateway, PostgresPgeStageStore, PostgresPrincipleLedgerStore,
    PostgresRawLogIndexStore, PostgresResourceEventStore, PostgresRuntimePrincipleStore,
    PostgresSnapshotStore, PostgresStateBackend, PostgresTasteIntentStore, PostgresUserStore,
    RelayReading, SendOutcome, DAG_LOCK_WORKSPACE_SQL, EVENTS_PAGE_SQL, LOG_LINES_PER_TASK,
    ROWS_KEPT_PER_PEER, ROWS_KEPT_PER_SESSION,
};

#[cfg(feature = "redis")]
pub use redis::{
    MemoryAgentRegistry, RedisAgentRegistry, RedisBackend, RedisKeyValueStore, RedisTraceStore,
};

pub use etcd::registry::EtcdAgentRegistry;

#[cfg(feature = "redis")]
pub use pools::RedisClient;
pub use pools::{ConfigPool, ExplainPool, MessagesPool, UsersPool};

pub use raw::{FileRawLogger, MemoryRawLogger, NoopRawLogger};

pub use backends::file_snapshot::FileSnapshotStore;
pub use backends::file_trace_store::FileTraceStore;
pub use backends::object_backends::{FileObjectBackend, S3ObjectBackend};
pub use backends::redis_state::RedisStateBackend;

#[cfg(feature = "s3")]
pub use s3::S3TraceStore;

#[cfg(feature = "livekit")]
pub use media::LiveKitMediaBackend;

pub use tier::migrator::{is_compressed, parse_log_date, tier_policy_from_config, TierMigrator};

pub use migrate::{
    detect_driver, discover_up_migrations, migrations_dir, Direction, Driver, Migration,
    MigrationStatus, Migrator,
};

pub use append_pressure_watch::StoragePressureWatch;
pub use checkpoint_cap::{CheckpointCap, CheckpointReading};
pub use db_surface::{DatabaseSurface, DbSurfaceReading};
pub use dlq::MemoryDeadLetterQueue;
pub use local_outbox::{LocalOutbox, OutboxRecord, OutboxSnapshot, OutboxState, OutboxStatus};
pub use metrics_retirement::{
    MetricsRetirement, RetirementOutcome, RetirementPass, ROSTERED_LABEL_SERIES, ROSTER_FRESH_SECS,
    ROSTER_LABEL, ROSTER_SERIES, SUPERSEDED_QUIET_SECS, SUPERSEDED_SHAPES,
};
pub use metrics_sample_cap::{MetricsSampleLog, SampleReading};
pub use observability_event_cap::{EventLogCap, EventSweepOutcome};
pub use owner_lease::{lease_holder, LeaseRow, PgOwnerLeaseBroker, LEASE_TABLE};
pub use partition_maintainer::PartitionMaintainer;
pub use task_event_retention::{TaskEventRetention, TaskEventRetentionOutcome};

pub mod plugin;

/// 按 `providers.storage` 造对象后端：重建命令与插件走同一个构造。
pub use plugin::build_object_backend;

/// The label naming where a reading's value came from.
///
/// The storage plugin publishes readings per source, and the panels that count
/// one source select by this label. Aliased to the core declaration rather than
/// spelled again: the word is the same one, and two names for it in the
/// declaring crates is how a rename lands on one site and misses the reader.
pub const LABEL_SOURCE: &str = cog_core::build_cache::SOURCE_LABEL;

/// 读数带上「为什么是这个值」时用的标签键。
pub const LABEL_REASON: &str = "reason";

/// 读数按「哪一档」归属时用的标签键。
pub const LABEL_TIER: &str = "tier";

/// 读数按「哪个连接池」归属时用的标签键。
pub const LABEL_POOL: &str = "pool";

/// 读数按「哪张表」归属时用的标签键。
pub const LABEL_TABLE: &str = "table";

/// 读数按「哪个消费方」归属时用的标签键。
pub const LABEL_CONSUMER: &str = "consumer";
#[cfg(feature = "redis")]
pub use dlq::RedisDeadLetterQueue;

/// The day key, declared where every crate can read it.
///
/// Re-exported rather than declared here: the same form also names the
/// day-scoped goal ids, and those are built by crates that do not depend on
/// storage. Two declarations would agree until one of them moved.
pub use cog_core::DAY_KEY_FORMAT;

/// The stem a raw log file written on `day` is named with.
///
/// The writer and the reader go through this one function rather than each
/// formatting the date themselves, so a change of form cannot land on one side
/// only.
pub fn log_file_stem(day: chrono::NaiveDate) -> String {
    cog_core::day_key(day)
}

/// 指标标签位上那两个词。各 crate 各声明一份是既有形状（编译器不比较），本 crate
/// 写标签时引用自己这一份，而不是在调用点再拼一遍字符串。
pub const LABEL_KIND: &str = "kind";
/// 见 [`LABEL_KIND`]。
pub const LABEL_VERSION: &str = "version";
/// 见 [`LABEL_KIND`]：这一格回答的是领域事实还是遥测。
pub const LABEL_CLASS: &str = "class";

/// 从流重建任务定义账：只读 `task_defined` 事件，重放每一版。
///
/// 不给 `task_id` 就是整本。`task_defined` 表是投影——删掉它，这一条能把行拼回来；
/// 反过来拼不回来，这正是「流是正本」的意思。
pub async fn rebuild_task_definitions(
    pool: &sqlx::PgPool,
    task_id: Option<&str>,
) -> Result<u64, cog_core::SFError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| cog_core::SFError::Database(format!("acquire a connection: {e}")))?;
    postgres::task_ledger::rebuild_definitions(&mut conn, task_id).await
}

/// 从流重建原则账的状态几格：每条原则最后一次被判成什么。
pub async fn rebuild_principle_states(pool: &sqlx::PgPool) -> Result<u64, cog_core::SFError> {
    postgres::principle_ledger_store::rebuild_states(pool).await
}

/// 一段会话在流上的样子：谁说的、什么时刻、正文。
pub use postgres::dialogue::{dialogue_for_session, DialogueLine};

/// 从流重建变更账：每个身份取最后一条 `change_judged`。
pub async fn rebuild_change_ledger(pool: &sqlx::PgPool) -> Result<u64, cog_core::SFError> {
    postgres::change_ledger_store::rebuild_from_events(pool).await
}

pub use postgres::change_candidate_store::{candidate_divergence, CandidateDivergence};
pub use postgres::change_ledger_store::{
    change_ledger_divergence, change_ledger_legacy_scope_facts, change_ledger_unreadable_facts,
    diff_change_accounts, fold_change_account, fold_change_account_from,
    project_change_ledger_incremental, read_table_account, ChangeDivergence, FoldedChangeAccount,
    FoldedCitation,
};
pub use postgres::item_events::item_definition;
pub use postgres::key_events::{keys, KeyEventStore};
pub use postgres::landing_states::{landing_states, LandingStateRow, PostgresLandingFacts};
pub use postgres::llm_call_events::{cache_miss_breaks, CacheMissClass};
pub use postgres::redaction_read::{redactions_for, RedactionRecord};
pub use postgres::task_ledger::{lease_from_stream, LeaseReading};
pub use postgres::terminal_revisions::{terminal_revisions_for, PostgresTerminalRevisions};

/// 从流重建一段会话的 `chat_turns`：轮的根是意图事件，因果字段是分组。
pub use postgres::chat_turn_rebuild::rebuild_chat_turns;
