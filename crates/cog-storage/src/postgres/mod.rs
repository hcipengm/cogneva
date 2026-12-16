/// Resolve the `<{prefix}:<word>}` slots a query template writes.
///
/// See [`cog_core::fill_slots`] for why a query may not spell a closed set's
/// word itself. Re-exported rather than reimplemented: the alert store fills
/// the same kind of slot from its own enum, and two copies of this rule would
/// be the very thing it exists to prevent.
pub(crate) use cog_core::fill_slots;

pub mod agent_message_store;
pub mod attempt_journal_store;
pub mod audit_recorder;
pub mod backup_run_store;
pub mod body_store;
pub mod change_candidate_store;
pub mod change_ledger_store;
pub mod chat_turn_rebuild;
pub mod chat_turn_store;
pub mod database_health;
pub mod dataset_catalog;
pub mod decision_stats_store;
pub mod dialogue;
pub mod doc_sync_store;
pub mod employee_events;
pub mod event_log;
pub mod evolution_lease;
pub mod governance_store;
pub mod hook_archive;
pub mod intent_events;
pub mod item_events;
pub mod key_events;
pub mod landing_states;
pub mod large_object;
pub mod llm_call_events;
pub mod message_events;
pub mod metrics_backend;
pub mod notification_store;
pub mod observability_gateway;
pub mod outbox_relay;
pub mod pge_stage_store;
pub mod principle_ledger_store;
pub mod project_audit_log;
pub mod projection_snapshot;
pub mod raw_log_index_store;
pub mod redaction;
pub mod redaction_read;
pub mod resource_event_store;
pub mod round_events;
pub mod runtime_principle_store;
pub mod snapshot_store;
pub mod state_backend;
pub(crate) mod state_reads;
pub(crate) mod task_ledger;
pub mod taste_intent_store;
pub mod terminal_revisions;
pub mod tool_call_events;
pub mod usage_backfill;
pub mod user_store;

pub use agent_message_store::{
    AgentMessage, AgentMessageStore, NewAgentMessage, PostgresAgentMessageStore, SendOutcome,
    ROWS_KEPT_PER_PEER,
};
pub use attempt_journal_store::PostgresAttemptJournal;
pub use audit_recorder::PostgresAuditRecorder;
pub use backup_run_store::PostgresBackupRunStore;
pub use change_ledger_store::PostgresChangeLedgerStore;
pub use chat_turn_store::{
    ChatAttachment, ChatAttachmentInfo, ChatToolCall, ChatToolCallStatus, ChatTurn, ChatTurnRecord,
    ChatTurnRole, ChatTurnStore, PostgresChatTurnStore, ROWS_KEPT_PER_SESSION,
};
pub use database_health::PgDatabaseHealth;
pub use dataset_catalog::{
    sha256_of, DatasetCatalog, DatasetEntry, NewDataset, PostgresDatasetCatalog,
};
pub use decision_stats_store::PostgresDecisionStatsStore;
pub use governance_store::PostgresGovernanceStore;
pub use hook_archive::{HookArchiveRow, PostgresHookArchive};
pub use metrics_backend::{gauge_latest_sql, PostgresMetricsBackend};
pub use notification_store::PostgresNotificationStore;
pub use observability_gateway::{PostgresObservabilityGateway, LOG_LINES_PER_TASK};
pub use outbox_relay::{relay_outbox, RelayReading};
pub use pge_stage_store::PostgresPgeStageStore;
pub use principle_ledger_store::PostgresPrincipleLedgerStore;
pub use project_audit_log::{AuditEntry, AuditRow, PgProjectAuditLog, ProjectAuditLog};
pub use raw_log_index_store::PostgresRawLogIndexStore;
pub use resource_event_store::PostgresResourceEventStore;
pub use runtime_principle_store::PostgresRuntimePrincipleStore;
pub use snapshot_store::PostgresSnapshotStore;
pub use state_backend::{
    venue_tasks_sql, PostgresStateBackend, DAG_LOCK_WORKSPACE_SQL, EVENTS_PAGE_SQL,
};
pub use taste_intent_store::PostgresTasteIntentStore;
pub use user_store::PostgresUserStore;

/// 信封里事件 id 那一列是定长的（26 个字母数字）：短的会被拒，或者被补齐到别人的
/// 形状。三个写入口（调用、工具调用、轮次）各写一遍这段断言时，改一处不会有任何
/// 报错——所以它只写这一份，用例调用它。
#[cfg(test)]
pub(crate) fn assert_envelope_width(make: impl Fn(&str) -> String) {
    for id in ["", "x", &"y".repeat(40)] {
        assert_eq!(make(id).len(), 26, "{id:?}");
    }
}
