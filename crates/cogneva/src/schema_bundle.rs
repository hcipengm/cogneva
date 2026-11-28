//! Every table the application's own stores create, in one list.
//!
//! Restoring a package means replaying, into an empty database, the schema the
//! *image being restored by* knows — before any `COPY` runs. The migrations are
//! only part of that schema: a store that creates its table on first start
//! leaves the table in the live database and in no migration file, so a restore
//! that ran migrations alone would land on a database that is missing every one
//! of those tables. That is not a near miss — the first `COPY` fails, and the
//! drill reports the package as unrestorable when it was the image that could
//! not rebuild its own shape.
//!
//! The list is made of the stores' own constants, not of text copied here, so a
//! store changing its table cannot leave this file behind. Order is real:
//! `platform_identities` and `notifications` reference `users`, so the tables
//! that carry foreign keys come after the table they point at. Everything else
//! is self-contained.
//!
//! Tables made by migrations, and the partitions the partition maintainer
//! creates under a migrated parent, are deliberately absent: the migrations
//! rebuild the parents, and a partition is data placed inside a table, not a
//! shape a fresh database needs in order to accept the rows.

/// The statements, in the order they may be run.
///
/// Strings rather than `&str` because one entry is built from a configurable
/// table name; the rest are constants borrowed from the stores that own them.
pub fn statements() -> Vec<String> {
    let mut statements = vec![
        // The user tables first: two later tables carry foreign keys onto them.
        cog_storage::postgres::user_store::ddl(),
        cog_storage::postgres::notification_store::create_table_sql(),
        cog_storage::postgres::snapshot_store::DDL.to_string(),
        cog_storage::postgres::hook_archive::DDL.to_string(),
        cog_storage::postgres::pge_stage_store::DDL.to_string(),
        cog_storage::postgres::audit_recorder::DDL.to_string(),
        cog_storage::postgres::taste_intent_store::DDL.to_string(),
        cog_storage::postgres::metrics_backend::DDL.to_string(),
        cog_storage::postgres::state_backend::ddl(),
        // The attempt journal is what a resumed attempt reads back; a restore
        // that rebuilt every other table but this one would leave the first
        // COPY of that journal with nowhere to land.
        cog_storage::postgres::attempt_journal_store::DDL.to_string(),
        cog_storage::postgres::observability_gateway::OBSERVABILITY_DDL.to_string(),
        cog_storage::owner_lease::DDL.to_string(),
        cog_observability::alert_store::ddl(),
        cog_observability::skip_store::DDL.to_string(),
        cog_observability::producer_heartbeat::ddl(),
        cog_observability::spend_verdict::DDL.to_string(),
        cog_observability::usage_store::ddl(),
        // 回填进度的水位表由 `usage_backfill` 自己在启动时建；恢复包也要能把它
        // 建出来，否则恢复之后第一页回填找不到那张表。
        cog_storage::postgres::usage_backfill::PROGRESS_DDL.to_string(),
        // The analytics table's name is a setting, so its schema comes from the
        // function the store itself calls rather than from a constant.
        cog_observability::analytics::postgres_table_ddl(
            cog_observability::analytics::DEFAULT_TABLE,
        ),
        cog_memory::postgres_schema::SCHEMA_ENTRIES_DDL.to_string(),
        cog_memory::postgres_schema::SCHEMA_ENTRIES_REPAIR.to_string(),
        cog_memory::postgres_schema::SCHEMA_ENTRIES_AFTER_REPAIR.to_string(),
        cog_memory::postgres_entry_store::SUMMARY_ENTRIES_DDL.to_string(),
        cog_memory::postgres_entry_store::SUMMARY_ENTRIES_REPAIR.to_string(),
    ];
    // The notification indexes are per-query rather than per-table, so they are
    // a separate list in the store that owns them.
    statements.extend(
        cog_storage::postgres::notification_store::CREATE_INDEX_SQL
            .iter()
            .map(|sql| sql.to_string()),
    );
    statements.into_iter().map(terminated).collect()
}

/// Make sure a run of text ends where the driver will see the end of a
/// statement.
///
/// A store runs its own text as the whole of a query, so a single statement
/// does not need a semicolon and several of them were written without one.
/// Glued one after another, a text without one would make the next statement's
/// opening words part of its own syntax — and the error names the statement
/// after the boundary rather than the one that is actually unfinished.
fn terminated(sql: String) -> String {
    let sql = sql.trim_end();
    if sql.ends_with(';') {
        sql.to_string()
    } else {
        format!("{sql}\n;")
    }
}

/// Run the list against a database that already has the migrations.
pub async fn apply(pool: &sqlx::PgPool) -> cog_core::SFResult<()> {
    let statements = statements();
    let borrowed: Vec<&str> = statements.iter().map(String::as_str).collect();
    cog_storage::schema_ddl::apply_all(pool, &borrowed).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The files the bundle draws from. A new store outside this list is not
    /// seen here — the scripts that census the tree cover discovery; this test
    /// covers the case that actually happens, a table added to a store that is
    /// already bundled.
    const SOURCES: &[&str] = &[
        include_str!("../../cog-storage/src/postgres/user_store.rs"),
        include_str!("../../cog-storage/src/postgres/notification_store.rs"),
        include_str!("../../cog-storage/src/postgres/snapshot_store.rs"),
        include_str!("../../cog-storage/src/postgres/hook_archive.rs"),
        include_str!("../../cog-storage/src/postgres/pge_stage_store.rs"),
        include_str!("../../cog-storage/src/postgres/audit_recorder.rs"),
        include_str!("../../cog-storage/src/postgres/taste_intent_store.rs"),
        include_str!("../../cog-storage/src/postgres/metrics_backend.rs"),
        include_str!("../../cog-storage/src/postgres/state_backend.rs"),
        include_str!("../../cog-storage/src/postgres/attempt_journal_store.rs"),
        include_str!("../../cog-storage/src/postgres/observability_gateway.rs"),
        include_str!("../../cog-storage/src/owner_lease.rs"),
        include_str!("../../cog-observability/src/alert_store.rs"),
        include_str!("../../cog-observability/src/skip_store.rs"),
        include_str!("../../cog-observability/src/producer_heartbeat.rs"),
        include_str!("../../cog-observability/src/spend_verdict.rs"),
        include_str!("../../cog-observability/src/usage_store.rs"),
        include_str!("../../cog-storage/src/postgres/usage_backfill.rs"),
        include_str!("../../cog-observability/src/analytics.rs"),
        include_str!("../../cog-memory/src/postgres_schema.rs"),
        include_str!("../../cog-memory/src/postgres_entry_store.rs"),
    ];

    /// The table names a piece of text creates. A name left as a `{placeholder}`
    /// is not a name yet, so it is not counted: those sites are the ones built
    /// from a function the bundle calls with its default table name.
    fn table_names(sql: &str) -> BTreeSet<String> {
        let needle = "CREATE TABLE IF NOT EXISTS";
        let mut names = BTreeSet::new();
        let mut rest = sql;
        while let Some(at) = rest.find(needle) {
            rest = &rest[at + needle.len()..];
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                names.insert(name);
            }
        }
        names
    }

    /// The batch that failed a rolling start has to be the batch the guard can
    /// answer: a table that already has every column the text names, and a
    /// text the guard reads as catalog facts, so the start returns before it
    /// asks for a lock rather than retrying for seventeen seconds and giving up.
    ///
    /// Written here because this is the only place holding both the real texts
    /// and the runner: the stores own their statements and never see the guard,
    /// so a shape the guard cannot read would leave the whole mechanism
    /// silently switched off for the batch it was written for.
    #[test]
    fn the_startups_table_batch_is_one_the_guard_can_answer_from_the_catalog() {
        for (name, text) in [
            (
                "SCHEMA_ENTRIES_DDL",
                cog_memory::postgres_schema::SCHEMA_ENTRIES_DDL.to_string(),
            ),
            (
                "SCHEMA_ENTRIES_AFTER_REPAIR",
                cog_memory::postgres_schema::SCHEMA_ENTRIES_AFTER_REPAIR.to_string(),
            ),
            // The alert table had one statement the guard could not read,
            // `ALTER COLUMN role DROP DEFAULT`. Opaque, it was sent on every
            // start, so it asked for ACCESS EXCLUSIVE on a live table every
            // start -- for a statement with nothing left to do after the
            // first. The shape is readable now; this entry is what keeps it so.
            ("alert_store::ddl", cog_observability::alert_store::ddl()),
        ] {
            assert!(
                cog_storage::schema_ddl::guard_reads(&text),
                "{name} is catalog-only, so a start against a database that already \
                 has it must not take a lock for it -- and it does just that unless \
                 every statement in it is a shape the guard reads"
            );
        }
        // The repair walks rows, which no catalog read can stand in for: it
        // must go on running, and its presence must not switch the guard off
        // for the DDL above (they are separate entries, run separately).
        assert!(
            !cog_storage::schema_ddl::guard_reads(
                cog_memory::postgres_schema::SCHEMA_ENTRIES_REPAIR
            ),
            "the repair changes rows, so it can never be answered from the catalog"
        );
    }

    /// The statements a start cannot be talked out of are the ones it must not
    /// be talked out of: a conditional block or a row repair, which do their
    /// work once, not a DDL shape the guard happens not to recognise -- that
    /// one is sent on every start, and its lock is taken on every start.
    ///
    /// Measured 2026-11-06: one opaque `DO` block in this text kept the whole
    /// batch running, and an incoming replica never started it -- it waited on
    /// `cog_dag_tasks` behind a `SELECT` that had been running for ninety
    /// minutes, for columns that had been there for months. The per-statement
    /// guard fixed that; this test is what stops the next unreadable DDL from
    /// re-arming it, because the fix then is one line here rather than a
    /// revision reported as undeployable.
    #[test]
    fn the_state_backends_startup_batch_is_opaque_only_where_it_must_be() {
        let opaque = cog_storage::schema_ddl::statements_the_guard_cannot_read(
            &cog_storage::postgres::state_backend::ddl(),
        )
        .expect("the runner splits this text with the same splitter");
        assert_eq!(
            opaque.len(),
            3,
            "a start re-sends every statement the guard cannot read: {opaque:#?}"
        );
        // The conditional rename: a no-op once the column has been renamed,
        // and unreadable because the answer is the body, not a name.
        assert!(
            opaque
                .iter()
                .any(|statement| statement.trim_start().starts_with("DO $$")),
            "the conditional rename must stay the first kind: {opaque:#?}"
        );
        // The append-only guard on the task ledger. It is conditional code on
        // purpose: `CREATE OR REPLACE FUNCTION` / `TRIGGER` run by two pods at
        // once answer `tuple concurrently updated`, so the guard takes an
        // advisory lock, looks, and creates only what is missing. On an
        // installed database it is one catalog read, and it never touches
        // either history table.
        assert!(
            opaque
                .iter()
                .any(|statement| statement.trim_start().starts_with("DO $$")
                    && statement.contains("task_ledger_history_is_append_only")),
            "one unreadable statement is the append-only guard: {opaque:#?}"
        );
        // And the advisory lock it takes first. That one is a plain `SELECT`
        // the guard does not read -- deliberately: it exists so the guard
        // block that follows it reads the catalog through a fresh snapshot
        // instead of a stale one (a lock wait does not refresh a statement's
        // snapshot, so lock-and-check in one statement recreates what the
        // neighbour just created). It takes no table lock and is re-sent on
        // every start; what it costs there is one uncontended lock.
        assert!(
            opaque.iter().any(|statement| statement
                .trim_start()
                .starts_with("SELECT pg_advisory_xact_lock(hashtext('cogneva:task-ledger")),
            "the other is the advisory lock the guard waits on: {opaque:#?}"
        );
    }

    /// The usage ledger's batch is the other text with statements a start
    /// cannot be talked out of: the key swaps and column additions that have
    /// to be conditional, because no catalog read answers "is this
    /// constraint's definition the one I want" and the column additions have
    /// no `IF NOT EXISTS`. Each is a `DO` block.
    ///
    /// Being opaque, they are re-sent on every start, which is why the count
    /// is pinned here: once the schema is right each block is catalog lookups
    /// and runs no DDL, so it takes no table lock. A further opaque statement
    /// would be a DDL shape nobody taught the guard -- and if that shape is a
    /// DDL rather than a lookup, it takes ACCESS EXCLUSIVE on every start, on
    /// a ledger that takes a write a second.
    #[test]
    fn the_usage_ledgers_startup_batch_is_opaque_only_where_it_must_be() {
        let opaque = cog_storage::schema_ddl::statements_the_guard_cannot_read(
            &cog_observability::usage_store::ddl(),
        )
        .expect("the runner splits this text with the same splitter");
        // 四条：窗口主键、rollup 的 origin 列、「花了 token 就得挂任务」那条不变式，
        // 以及正文的搬迁（老行把正文留在原列里，直到搬完为止——删列会毁掉尚未搬走的
        // 那一份）。前三类都必须写成 `DO` 块而不是平语句：这一批每条都会重跑，而
        // 建第二遍约束、重复加列都是错误；建不起来的代价落在「建表」这一步。
        assert_eq!(
            opaque.len(),
            4,
            "a start re-sends every statement the guard cannot read: {opaque:#?}"
        );
        for statement in &opaque {
            assert!(
                statement.trim_start().starts_with("DO $"),
                "only the conditional key swaps may stay opaque; anything else \
                 here is a DDL shape to teach the guard: {:.120}",
                statement
            );
        }
    }

    /// Gluing in a text that ends mid-statement makes the *next* statement
    /// the one the error names, so the boundary is checked here rather than
    /// left to be rediscovered from a syntax error pointing at the wrong line.
    #[test]
    fn every_entry_ends_where_the_driver_sees_a_statement_end() {
        for statement in statements() {
            assert!(
                statement.trim_end().ends_with(';'),
                "entry does not end with a semicolon: {statement:.80}"
            );
        }
    }

    /// A table a bundled store creates must be in the bundle, and the bundle
    /// must not carry a table no store creates.
    ///
    /// The failure this catches is the one that made the restore drill red: a
    /// store grew a table, the app created it on first start, and the restore
    /// replayed a schema that had never heard of it. Neither the compiler nor
    /// any runtime test would say so — the drift is between two lists that are
    /// never read together.
    #[test]
    fn the_bundle_names_exactly_the_tables_the_stores_create() {
        let mut declared: BTreeSet<String> = SOURCES.iter().flat_map(|s| table_names(s)).collect();
        // The analytics table's name is a placeholder in the source, so the
        // declared side has to be rendered through the same function the
        // bundle calls. This one entry is checked for presence, not for text.
        declared.extend(table_names(
            &cog_observability::analytics::postgres_table_ddl(
                cog_observability::analytics::DEFAULT_TABLE,
            ),
        ));
        let bundled: BTreeSet<String> = statements().iter().flat_map(|s| table_names(s)).collect();
        let missing: Vec<&String> = declared.difference(&bundled).collect();
        let extra: Vec<&String> = bundled.difference(&declared).collect();
        assert!(
            missing.is_empty(),
            "stores create tables the restore would not rebuild: {missing:?}"
        );
        assert!(
            extra.is_empty(),
            "the bundle carries tables no bundled store creates: {extra:?}"
        );
    }
}
