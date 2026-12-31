//!PostgreSQL-backed store for the change ledger.
//!
//!One writer, and that writer is a lease-elected loop. The ledger's whole value
//!is that there is *one* account, so the write path here is built for a single
//!caller rather than arbitrating between several: what a second concurrent
//!writer would produce is two versions of the same account and no way to say
//!which one is the ledger.
//!
//!The table is created by the storage migrations, not by an `init_schema` on
//!this type. Its columns are the contract's own key -- kind, scope, literal --
//!and a second CREATE TABLE here would be a second definition of that key: the
//!two would drift, and the one that wins is whichever ran last.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use cog_core::{
    BlockCensus, BlockedReason, BlockingHolder, BlockingSurface, ChangeBlock, ChangeFunnelDay,
    ChangeIdentity, ChangeLedgerEvent, ChangeLedgerRow, ChangeLedgerStore, ChangeMeasurement,
    ChangePriority, ChangeReading, ChangeReopen, ChangeSource, ChangeState, DemandClosure,
    DispatchState, LandedTally, PoolWait, RalphIteration, RemeasureBacklog, RetireReason, SFError,
    SFResult, UsageResult, WriteWindow,
};

/// Resolve the state and reason words a query template names.
///
/// A query that spells a state is a second copy of a word
/// [`ChangeState::as_str`] already decides, and the two agree only until one is
/// renamed. The failure is quiet in the way that matters for a ledger: a
/// predicate matching the old spelling returns no rows, and no rows is what a
/// ledger with nothing outstanding returns -- `outstanding` reports an empty
/// queue, `demand_closure` reports every demand satisfied or every demand owed
/// depending on which half drifted, and neither is an error anyone sees.
///
/// So the templates write `{state:landed}` or `{reason:surface_moved}` and this
/// fills them. The slot is named after the value it resolves, and the list is
/// the enum's own `ALL`, so a variant added to the set is fillable without
/// anyone extending a second table here.
///
/// The blocked reason is the same shape on an orthogonal axis: `{blocked:...}`
/// names the wait, and a stale spelling there would make the stamp overwrite a
/// block somebody else set, or the clear miss the rows it was meant to release.
fn fill_vocabulary(template: &str) -> String {
    let mut slots: Vec<(&str, &str)> = Vec::new();
    for state in ChangeState::ALL {
        slots.push(("state", state.as_str()));
    }
    for reason in RetireReason::ALL {
        slots.push(("reason", reason.as_str()));
    }
    for blocked in BlockedReason::ALL {
        slots.push(("blocked", blocked.as_str()));
    }
    cog_core::fill_slots(template, &slots)
}

/// A read over the ledger's own columns, with every state word filled in.
///
/// The column list is interpolated once here rather than in each statement, so a
/// reader cannot come back with a different column order -- and the templates
/// below stay plain string literals, which is what lets them name `{state:...}`
/// slots without doubling every brace for `format!`.
fn read_sql(rest: &str) -> String {
    fill_vocabulary(&format!("SELECT {ROW_COLUMNS} {rest}"))
}

/// Every read returns these, in one place so no two readers can come back with
/// differently ordered columns.
/// The citations as the row's readers receive them: one array, ordered by the
/// document that made it.
///
/// `sources` was a jsonb array on the row. An array of objects with keys is a
/// second table written into a cell: the four keys were read by name
/// (`->>'block'` counted, `->>'doc'` filtered), nothing could be indexed, and
/// two writers citing the same change rewrote the whole array. As a table each
/// citation is a row, the doc is part of its key, and the queries above are
/// `WHERE`s rather than key lookups into a document.
///
/// The array is built here, per read, so there is no second stored copy to
/// drift: the state a reader sees is computed from `change_ledger_sources` at
/// the moment it is asked for. `l` is the row source at every call site.
const ROW_COLUMNS: &str = "kind, scope, literal, task_id, state, title, assertion, \
                           COALESCE((SELECT jsonb_agg(jsonb_build_object( \
                                            'doc', s.doc, 'verdict', s.verdict, \
                                            'priority', s.priority, 'block', s.block) \
                                        ORDER BY s.doc) \
                                       FROM change_ledger_sources s \
                                      WHERE s.kind = l.kind AND s.scope = l.scope \
                                        AND s.literal = l.literal), '[]'::jsonb) AS sources, \
                           first_seen_at, measured_at, measured_rev, delivered_rev, landed_at, \
                           unsettled_reason, retire_reason, retired_at";

/// Every write-window column the reading needs, in one place so the query and
/// the row it is read into cannot name different fields.
///
/// Unordered on purpose: the reduction to counts happens in the caller, which
/// needs no order, and an `ORDER BY` here would be a promise the reading never
/// reads.
const WRITE_WINDOW_COLUMNS_SQL: &str = "SELECT window_id, path_scope, writer, approver, \
     requested_at, approved_at, expires_at, revoked_at FROM write_windows";

/// How wide each keyed identity part may be, taken from the columns that key
/// them rather than from what a caller would like to write.
///
/// The bounds are the narrower dialect's (MySQL cannot key an unbounded TEXT
/// column), so one set governs both. Widths are counted in characters, which is
/// what both dialects' VARCHAR lengths mean.
// cap: fixed — 取的是更窄那个方言的宽度（MySQL 不能给无界 TEXT 建键），一套管两边
// keep: 删掉这个界：取的是更窄那个方言的宽度（MySQL 不能给无界 TEXT 建键），一套管两边
// not-a-bound: 取的是更窄那个方言的宽度（MySQL 不能给无界 TEXT 建键），一套管两边
const KIND_MAX: usize = 32;
// cap: fixed — the identity's scope column width, pinned by the narrower dialect's index limit
// keep: 删掉后 scope 列超出较窄方言的索引上限，建索引失败；由「较窄方言的索引上限」兜住
const SCOPE_MAX: usize = 191;
// cap: fixed — the identity's literal column width, a schema limit shared by both dialects
// keep: 删掉后 literal 列在两种方言之间一半能写一半被拒；由「两种方言共用的 schema 上限」兜住
const LITERAL_MAX: usize = 512;
// cap: fixed — a writer-side cap on one citation's document; the citations live in change_ledger_sources
// keep: 删掉后回到「a writer-side cap on one citation's document; the citations live in change_ledger_sources」所描述的情形；由这条约定兜住
const DOC_MAX: usize = 512;

/// PostgreSQL change ledger store.
#[derive(Clone)]
pub struct PostgresChangeLedgerStore {
    pool: PgPool,
    /// 事件流的写口；没接上时只写表（读切换之前两者并存）。
    events: Option<std::sync::Arc<dyn cog_core::EventStore>>,
}

impl PostgresChangeLedgerStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool, events: None }
    }

    /// 接上事件流：每一次测量同时落一条事实，账本行成为它的投影。
    pub fn with_events(mut self, events: std::sync::Arc<dyn cog_core::EventStore>) -> Self {
        self.events = Some(events);
        self
    }

    /// A row as callers see it, or why it cannot be one.
    ///
    /// An unreadable row fails the read instead of being skipped. A dropped row
    /// is indistinguishable from one that is not outstanding, and the reader
    /// acts on that difference: it would stop measuring a change that is still
    /// owed, and the ledger would look like progress.
    fn row_to_entry(row: &sqlx::postgres::PgRow) -> Result<ChangeLedgerRow, String> {
        let mut identity = ChangeIdentity::new(
            row.try_get::<String, _>("kind")
                .map_err(|e| format!("kind: {e}"))?,
            row.try_get::<String, _>("scope")
                .map_err(|e| format!("scope: {e}"))?,
            row.try_get::<String, _>("literal")
                .map_err(|e| format!("literal: {e}"))?,
        );
        identity.task_id = row
            .try_get::<Option<String>, _>("task_id")
            .map_err(|e| format!("task_id: {e}"))?;
        let state: String = row.try_get("state").map_err(|e| format!("state: {e}"))?;
        let state = state
            .parse::<ChangeState>()
            .map_err(|e| format!("state column holds {e}"))?;
        let sources: serde_json::Value = row
            .try_get("sources")
            .map_err(|e| format!("sources: {e}"))?;
        let sources: Vec<ChangeSource> = serde_json::from_value(sources)
            .map_err(|e| format!("sources column unparsable: {e}"))?;
        // The reason is parsed from its name the same way the state is: a value
        // the closed set does not hold fails the read rather than being skipped,
        // because a retirement whose reason could not be read would be a deletion
        // again -- the row would be out of the outstanding set with nothing to
        // say why.
        let retire_reason: Option<String> = row
            .try_get("retire_reason")
            .map_err(|e| format!("retire_reason: {e}"))?;
        let retire_reason = retire_reason
            .map(|name| {
                name.parse::<RetireReason>()
                    .map_err(|e| format!("retire_reason column holds {e}"))
            })
            .transpose()?;
        // The unsettled reason is read as it stands rather than parsed into a
        // closed set: the vocabulary is the judge's, which this crate does not
        // depend on, and the column's own constraint already refuses a value
        // outside the set, so there is nothing here for a parse to catch that the
        // write did not.
        let unsettled_reason: Option<String> = row
            .try_get("unsettled_reason")
            .map_err(|e| format!("unsettled_reason: {e}"))?;
        Ok(ChangeLedgerRow {
            identity,
            state,
            title: row.try_get("title").map_err(|e| format!("title: {e}"))?,
            assertion: row
                .try_get("assertion")
                .map_err(|e| format!("assertion: {e}"))?,
            sources,
            first_seen_at: row
                .try_get("first_seen_at")
                .map_err(|e| format!("first_seen_at: {e}"))?,
            measured_at: row
                .try_get("measured_at")
                .map_err(|e| format!("measured_at: {e}"))?,
            measured_rev: row
                .try_get("measured_rev")
                .map_err(|e| format!("measured_rev: {e}"))?,
            delivered_rev: row
                .try_get("delivered_rev")
                .map_err(|e| format!("delivered_rev: {e}"))?,
            landed_at: row
                .try_get("landed_at")
                .map_err(|e| format!("landed_at: {e}"))?,
            unsettled_reason,
            retire_reason,
            retired_at: row
                .try_get("retired_at")
                .map_err(|e| format!("retired_at: {e}"))?,
        })
    }

    fn entries(
        rows: Result<Vec<sqlx::postgres::PgRow>, sqlx::Error>,
    ) -> SFResult<Vec<ChangeLedgerRow>> {
        let rows = rows.map_err(|e| SFError::Database(e.to_string()))?;
        rows.iter()
            .map(|row| Self::row_to_entry(row).map_err(SFError::Database))
            .collect()
    }

    /// A queued declaration as the reading it will be folded as.
    ///
    /// A row that cannot be read into a reading fails the fold rather than being
    /// skipped: a dropped declaration is indistinguishable from one that was
    /// never made, and the ledger would look caught up while a change it was
    /// told about sits queued forever.
    fn row_to_reading(row: &sqlx::postgres::PgRow) -> Result<ChangeReading, String> {
        Ok(ChangeReading {
            identity: ChangeIdentity::new(
                row.try_get::<String, _>("kind")
                    .map_err(|e| format!("kind: {e}"))?,
                row.try_get::<String, _>("scope")
                    .map_err(|e| format!("scope: {e}"))?,
                row.try_get::<String, _>("literal")
                    .map_err(|e| format!("literal: {e}"))?,
            ),
            title: row
                .try_get::<Option<String>, _>("title")
                .map_err(|e| format!("title: {e}"))?,
            assertion: row
                .try_get::<Option<String>, _>("assertion")
                .map_err(|e| format!("assertion: {e}"))?,
            source: ChangeSource {
                doc: row
                    .try_get::<String, _>("doc")
                    .map_err(|e| format!("doc: {e}"))?,
                verdict: row
                    .try_get::<Option<String>, _>("verdict")
                    .map_err(|e| format!("verdict: {e}"))?,
                priority: row
                    .try_get::<String, _>("priority")
                    .map_err(|e| format!("priority: {e}"))?
                    .parse()
                    .map_err(|e| format!("priority: {e}"))?,
                block: row
                    .try_get::<String, _>("block")
                    .map_err(|e| format!("block: {e}"))?
                    .parse()
                    .map_err(|e| format!("block: {e}"))?,
            },
        })
    }
}

/// Add a reading's source to a row that may already cite other documents.
///
/// A document cited once keeps its entry -- one entry per document, rebuilt when
/// what the document says about the change has moved. The rule used to be that an
/// existing entry was left exactly as it was, on the grounds that a document
/// whose verdict changed is applied by withdrawing its declaration and reading it
/// again. The withdrawal is real and works on the intake; what it does not reach
/// is this row. Withdrawing and re-declaring writes the corrected declaration,
/// the fold records it, and this clause then found the document already cited and
/// kept the entry it had, so the row went on citing the verdict the document made
/// first -- and the disagreement between a document's claim and a measurement,
/// which is the reading the account exists to produce, was reported against a
/// claim the document no longer made. Where the entry is keyed by the document,
/// "what this document said" has to be what it says now.
///
/// The rewrite is guarded twice: an entry is added for a document not yet cited,
/// and an entry already there is rebuilt only when what it says about the change
/// actually differs -- its verdict or the band it asked for. Without the second
/// guard every re-reading of an unchanged document would rewrite the row, which
/// is a write per citation per pass for no reading. Rebuilding rather than
/// appending keeps one entry per document: two entries for one document would be
/// the same merge the guard exists to avoid, in the other direction.
///
/// The band is part of what the entry says for the same reason the verdict is:
/// re-prioritising a change is a withdrawal and a fresh declaration, which lands
/// here as the same document citing the same identity with a different band, and
/// a clause that kept the old entry would leave the row reading at the urgency
/// the document no longer asks for. There is no default band anywhere in this
/// path -- a declaration that states none is stored as `unstated`, which is a
/// band a reader can see rather than a value it has to guess at.
///
/// `first_seen_rev` is written only on the row's first entry and never refreshed:
/// the conflict clause leaves it alone, so a second document citing an existing
/// change does not move the revision that change entered at. It is the tree the
/// row entered at, not the tree this reading was made against.
///
/// A new row enters as `pending`, not as `undecided`. `undecided` is not "nobody
/// has looked yet": it is the state a measurement writes when a check could not
/// be settled for a reason that is a property of the row, and it is coupled to
/// that reason -- there is no way to build a reason-less `undecided`
/// measurement, and a row carrying one reads as a stuck row whose reason was
/// lost. A declaration nobody has measured yet is neither: it is work still
/// owed, which is what `pending` says, and `measured_at IS NULL` is what tells a
/// reader it has not been looked at. Writing `undecided` here would state a
/// verdict no look reached and hide the row in the reason-less bucket reserved
/// for rows that predate the reason column.
///
/// The parameters are, in order: kind, scope, literal, title, assertion, doc,
/// verdict, band, face, entry revision. The tenth is the last *column* but not
/// the last parameter -- it takes the value slot after `sources`, whose
/// expression needs the band and the face before it. That gap is where a bind
/// can be written down in the wrong place and still compile: binding the band
/// after the revision made the band column hold a revision, and nothing but a
/// live database reading the row back could tell. The parameter list is written
/// here, next to the statement, because the numbering is not the column order.
const RECORD_READING_SQL_TEMPLATE: &str = "\
WITH ledger_row AS (\
    INSERT INTO change_ledger (kind, scope, literal, task_id, state, title, assertion, first_seen_rev)
    VALUES ($1, $2, $3, $11, '{state:pending}', $4, $5, $10)
    ON CONFLICT (kind, scope, literal) DO UPDATE SET
        task_id = COALESCE(EXCLUDED.task_id, change_ledger.task_id),
        title = COALESCE(EXCLUDED.title, change_ledger.title),
        assertion = COALESCE(EXCLUDED.assertion, change_ledger.assertion)
    RETURNING kind, scope, literal\
)
INSERT INTO change_ledger_sources (kind, scope, literal, doc, verdict, priority, block)
SELECT ledger_row.kind, ledger_row.scope, ledger_row.literal, $6, $7, $8, $9 FROM ledger_row
ON CONFLICT (kind, scope, literal, doc) DO UPDATE SET
    verdict = EXCLUDED.verdict,
    priority = EXCLUDED.priority,
    block = EXCLUDED.block
 WHERE (change_ledger_sources.verdict, change_ledger_sources.priority, change_ledger_sources.block)
       IS DISTINCT FROM (EXCLUDED.verdict, EXCLUDED.priority, EXCLUDED.block)";

/// 重算一行台账的两个排序值，从它的引用表读。
///
/// 069 的 `priority_rank` 与 087 的 `block` 原本是**生成列**，表达式读 `sources`。
/// 生成列不能引用别的表，所以引用搬走之后它们变成普通列，由这一条语句在写引用的
/// 同一条事务里重算。计算本身没有第二份：两个 `change_ledger_*(jsonb)` 函数原样
/// 复用，这里只是把引用表的行拼回它们认得的数组。
const RECOUNT_SQL: &str = "\
UPDATE change_ledger c \
   SET priority_rank = change_ledger_priority_rank(sub.citations), \
       block = change_ledger_block(sub.citations) \
  FROM (SELECT COALESCE(jsonb_agg(jsonb_build_object('priority', s.priority, \
                                                   'block', s.block)), '[]'::jsonb) \
               AS citations \
          FROM change_ledger_sources s \
         WHERE s.kind = $1 AND s.scope = $2 AND s.literal = $3) sub \
 WHERE c.kind = $1 AND c.scope = $2 AND c.literal = $3";

/// Write one measurement, with every time taken from the database clock.
///
/// `landed_at` is kept from the first measurement that found it landed and
/// cleared when a later one does not, so a row that stopped being satisfied
/// reads as outstanding rather than as done-and-forgotten. `retired_at` and
/// `retire_reason` follow the same rule: a retirement is what the current
/// measurement found, so a later measurement of any other state clears both, and
/// a row that is re-examined back out of `retired` does not keep a reason beside
/// a state it no longer describes. The times come from `now()` in the same
/// statement that writes the state: taken from the caller instead, a completion
/// time would be a value the measured side supplies.
///
/// Both reasons are written exactly as the measurement carries them -- `NULL` for
/// every state but the one each belongs to -- so the row and the state agree by
/// construction, the same way `landed` agrees with `landed_at`. Every state
/// except `retired` clears `retire_reason`, and every state except `undecided`
/// clears `unsettled_reason`: a reason left beside a state it does not describe
/// would read as one, so a row re-measured out of `undecided` does not keep the
/// reason beside a state that is no longer undecided.
///
/// The revision is the caller's, and it takes the caller's `NULL` with it: a
/// measurement that named no revision must clear whatever revision was there
/// rather than leave a stale one beside a fresh state, which would read as a
/// state measured against a tree it was never measured against.
///
/// `first_seen_rev` is the one revision this statement does *not* overwrite: it
/// is the tree the row entered at, stamped once and left, the same rule
/// `first_seen_at` follows. Only a measurement that *creates* the row sets it --
/// such a row entered by being measured, so its entry revision is this
/// measurement's. A row that already existed, whether folded in from a reading or
/// measured before, keeps the revision it entered at, which is why the conflict
/// clause leaves the column alone.
///
/// One statement writes both halves. The account keeps the current state by
/// overwriting it, so the transition has to be captured in the same statement
/// that overwrites it -- a second statement could fail on its own and leave the
/// account moved with no event saying it moved, which is the exact reading this
/// table exists to make impossible. The `prior` branch reads the account at the
/// statement's snapshot, i.e. the state the row had *before* this measurement,
/// and the event is written only when the state actually differs: a
/// re-measurement that finds the same state is already `measured_at`, and writing
/// it here would make this table a copy of the measurement loop.
///
/// A row this statement creates has no prior state, so `from_state` is NULL and
/// the event reads as "entered". That is also why the comparison is
/// `IS DISTINCT FROM`: with plain `<>` a first measurement would compare against
/// NULL, match nothing, and the row would enter the account silently.
///
/// `parent_observation` follows `landed_at`, not `measured_rev`: the parent
/// reading describes the landing that first satisfied the row, so it is taken
/// from the first measurement that produced one and never overwritten by a
/// later pass. A later pass measures a *later* parent -- the tree has moved --
/// and writing that over the arrival reading would say this row entered from a
/// tree it was never absent from. Only a row that re-enters `landed` after
/// being reopened has no earlier reading, and takes the new one.
///
/// The three columns describing a wait -- its reason, its condition and when it
/// started -- are cleared by any measurement that does not leave the row owed
/// and waiting: a landing, and a retirement. A retirement no longer has a state
/// of its own -- the row stays `pending` and carries `retire_reason` -- so the
/// state alone cannot say it: the row is judged out of the account and no longer
/// asks the tree for anything, which is exactly the shape a wait must not stay
/// on. Left behind it keeps counting in every census that groups by reason.
/// Measured on the live account: a row retired minutes earlier still carried the
/// pool's reason, and the blocked reading came out one row larger than the
/// pending set it was describing. A measurement that still leaves the row owed
/// keeps the wait it found -- stamping and clearing are the passes that decide
/// those, and re-measuring a row is not one of them.
const APPLY_MEASUREMENT_SQL_TEMPLATE: &str = "\
WITH prior AS (
    SELECT state AS before FROM change_ledger
     WHERE kind = $1 AND scope = $2 AND literal = $3
), applied AS (
    INSERT INTO change_ledger (
        kind, scope, literal, task_id, state, measured_rev, retire_reason, unsettled_reason,
        parent_observation,
        first_seen_rev,
        measured_at, landed_at, retired_at
    )
    VALUES (
        $1, $2, $3, $9, $4, $5, $6, $7,
        $8,
        $5,
        now(),
        CASE WHEN $4 = '{state:landed}' THEN now() ELSE NULL END,
        CASE WHEN $6 IS NOT NULL THEN now() ELSE NULL END
    )
    ON CONFLICT (kind, scope, literal) DO UPDATE SET
        task_id = COALESCE(EXCLUDED.task_id, change_ledger.task_id),
        state = EXCLUDED.state,
        measured_rev = EXCLUDED.measured_rev,
        retire_reason = EXCLUDED.retire_reason,
        unsettled_reason = EXCLUDED.unsettled_reason,
        parent_observation = COALESCE(change_ledger.parent_observation,
                                      EXCLUDED.parent_observation),
        measured_at = now(),
        landed_at = CASE
            WHEN EXCLUDED.state = '{state:landed}' THEN COALESCE(change_ledger.landed_at, now())
            ELSE NULL
        END,
        retired_at = CASE
            WHEN EXCLUDED.retire_reason IS NOT NULL
                THEN COALESCE(change_ledger.retired_at, now())
            ELSE NULL
        END,
        -- A wait describes work the account is still asking the tree about; a
        -- judged-out row is not asking. See the note above this statement.
        blocked_reason = CASE
            WHEN EXCLUDED.state = '{state:pending}' AND EXCLUDED.retire_reason IS NULL
                THEN change_ledger.blocked_reason
            ELSE NULL
        END,
        unblock_condition = CASE
            WHEN EXCLUDED.state = '{state:pending}' AND EXCLUDED.retire_reason IS NULL
                THEN change_ledger.unblock_condition
            ELSE NULL
        END,
        blocked_since = CASE
            WHEN EXCLUDED.state = '{state:pending}' AND EXCLUDED.retire_reason IS NULL
                THEN change_ledger.blocked_since
            ELSE NULL
        END
    RETURNING state, measured_rev, retire_reason, unsettled_reason
), moved AS (
    INSERT INTO change_ledger_event (
        kind, scope, literal, from_state, to_state, measured_rev,
        retire_reason, unsettled_reason
    )
    SELECT $1::varchar, $2::varchar, $3::varchar,
           prior.before, applied.state, applied.measured_rev,
           applied.retire_reason, applied.unsettled_reason
      FROM applied LEFT JOIN prior ON TRUE
     WHERE prior.before IS DISTINCT FROM applied.state
)
SELECT 1";

/// Count the demands the tree has answered against the ones still owed.
///
/// One declaration per row of the intake, matched to the account on the identity
/// it names. `LEFT JOIN` and `IS DISTINCT FROM 'landed'` rather than `l.state <>
/// 'landed'`: a declaration whose change never entered the account has no state,
/// and a plain comparison against NULL matches nothing -- which would file the
/// most-owed demand there is as neither owed nor satisfied and quietly lose it
/// from both halves of the reading.
const DEMAND_CLOSURE_SQL_TEMPLATE: &str = "\
SELECT count(*) FILTER (WHERE l.state = '{state:landed}') AS satisfied, \
       count(*) FILTER (WHERE l.state IS DISTINCT FROM '{state:landed}') AS owed \
  FROM change_ledger_declared d \
  LEFT JOIN change_ledger l \
    ON (l.kind, l.scope, l.literal) = (d.kind, d.scope, d.literal)";

/// What the account is holding in front of the rest of itself.
///
/// A holder is a change a commit delivered while the account still owes it: the
/// line is carrying a claim the tree has not confirmed. What it holds is every
/// other row measured on that same revision -- those measurements stand on a
/// tree that contains a change nobody has confirmed, so the honest description
/// of them is "not settled yet", and the holder is the row to look at first.
/// This is the only blocking relation the account can measure about itself:
/// which gates are red and who is waiting on a build are held by processes
/// outside it, while delivery and measurement are its own facts.
///
/// `DISTINCT` on the held rows, because a row measured at a revision that two
/// holders both delivered is one row behind two changes, not two rows.
///
/// `block_conflicts` is the ambiguity the folded `block` column cannot state:
/// it folds both "nobody named a face" and "two documents named different
/// faces" to `none`, and a reader that saw only the column would read a
/// disagreement as silence.
const BLOCKING_SURFACE_SQL_TEMPLATE: &str = "\
WITH holder AS ( \
    SELECT kind, scope, literal, delivered_rev FROM change_ledger \
     WHERE delivered_rev IS NOT NULL AND state = '{state:pending}' \
), held AS ( \
    SELECT DISTINCT l.kind, l.scope, l.literal \
      FROM change_ledger l JOIN holder h ON l.measured_rev = h.delivered_rev \
     WHERE (l.kind, l.scope, l.literal) IS DISTINCT FROM (h.kind, h.scope, h.literal) \
) \
SELECT (SELECT count(*) FROM holder) AS holders, \
       (SELECT count(*) FROM held) AS held_landings, \
       (SELECT count(*) FROM change_ledger l \
         WHERE l.state = '{state:pending}' \
           AND (SELECT count(DISTINCT s.block) \
                  FROM change_ledger_sources s \
                 WHERE s.kind = l.kind AND s.scope = l.scope AND s.literal = l.literal \
                   AND s.block <> 'none') > 1) \
           AS block_conflicts";

/// The owed set and the landed set, grouped by the face the documents named.
///
/// Terminal states other than `landed` are left out for the reason the account's
/// own census leaves them out: a retired row's question is answered, and
/// counting it as owed would make every finished face look like it still owes
/// work forever.
///
/// The age is `COALESCE(measured_at, first_seen_at)` rather than `measured_at`
/// alone. A row that has never been measured is not ageless -- it has been
/// waiting since it entered -- and taking `NULL` as the answer would let a face
/// full of never-measured rows report no wait at all.
const BLOCKING_HOLDERS_SQL_TEMPLATE: &str = "\
SELECT h.kind, h.scope, h.literal, \
       (SELECT count(DISTINCT (l.kind, l.scope, l.literal)) \
          FROM change_ledger l \
         WHERE l.measured_rev = h.delivered_rev \
           AND (l.kind, l.scope, l.literal) IS DISTINCT FROM (h.kind, h.scope, h.literal)) \
         AS held \
  FROM change_ledger h \
 WHERE h.delivered_rev IS NOT NULL AND h.state = '{state:pending}' \
 ORDER BY held DESC, h.kind, h.scope, h.literal";

/// `undecided` gets its own arm rather than being folded into `owed`.
///
/// The reader counts the four buckets by name, and a bucket this query never
/// emits can only ever be counted as zero -- which is exactly what a face with
/// nothing undecided in it also reads as. The row is still owed work (the
/// reader adds the undecided bucket to the owed one), but "owed because it is
/// queued" and "owed because a look could not settle it" are different debts,
/// and only the second one has somebody to go and ask.
///
/// Every state the vocabulary knows is named here, including the three that
/// share the owed bucket, so the `ELSE` is not what decides where a state goes.
/// A state added later would otherwise appear as owed work without anybody
/// having said that it is, and the count would be right while the reading was
/// wrong -- the same shape as the missing `undecided` arm, one state later. The
/// `ELSE` stays as the answer for a row whose state is not in the vocabulary at
/// all, which a test cannot enumerate; naming the states here is what makes that
/// unreachable for the ones it can.
const BLOCK_CENSUS_SQL_TEMPLATE: &str = "\
SELECT block, \
       CASE WHEN state = '{state:landed}' THEN '{state:landed}' \
            WHEN retire_reason IS NOT NULL THEN 'retired' \
            WHEN unsettled_reason IS NOT NULL THEN 'undecided' \
            ELSE 'owed' END AS state, \
       count(*) AS n, \
       max(EXTRACT(EPOCH FROM (now() - COALESCE(measured_at, first_seen_at))))::float8 \
         AS oldest_unmeasured_secs, \
       min(EXTRACT(EPOCH FROM (now() - GREATEST(COALESCE(measured_at, first_seen_at), \
                                                COALESCE(landed_at, first_seen_at)))))::float8 \
         AS newest_activity_secs \
  FROM change_ledger \
 GROUP BY 1, 2";

/// Append one reopen: a row the account had as done whose check no longer holds.
///
/// A plain insert with no conflict clause, like every other observation kept
/// here: the identity is not this table's key, because a row reopened twice was
/// two facts about the tree, and an upserted row could only ever answer the last
/// one. The time is the database's own, from the column default, so no caller
/// supplies the moment it is recorded.
const RECORD_REOPEN_SQL: &str = "\
INSERT INTO change_reopen (kind, scope, literal, was_landed_at, measured_rev, scope_present) \
VALUES ($1, $2, $3, $4, $5, $6)";

/// Stamp the commit that delivered a row's change, and only while nothing has.
///
/// The `delivered_rev IS NULL` guard is what makes the first sighting win: the
/// log is read newest first, and a change landed twice would otherwise have its
/// delivery moved to the later commit on every pass -- a reading that changes
/// while the fact it reports does not.
///
/// A row that does not exist matches nothing, which is the right answer: the
/// delivery arrives after the change entered the account, and a trailer whose
/// row is not there is a commit for a change this ledger was never told about.
const RECORD_DELIVERY_SQL: &str = "\
UPDATE change_ledger SET delivered_rev = $4
 WHERE kind = $1 AND scope = $2 AND literal = $3 AND delivered_rev IS NULL";

/// Say why the outstanding queue is not moving: the pool has no upstream that
/// can serve.
///
/// `COALESCE` keeps the first moment the row was found stuck rather than the
/// latest pass that found it again, because the reading a person acts on is
/// "waiting since", not "still waiting as of the last four minutes". The `OR`
/// clause is what keeps this write narrow: a row somebody blocked for a reason
/// of their own is not this pass's to relabel -- overwriting it would erase the
/// one fact that distinguished "waiting on a person" from "waiting on a pool",
/// which is the whole point of the column.
const STAMP_POOL_BLOCK_SQL_TEMPLATE: &str = "\
UPDATE change_ledger
   SET blocked_reason = '{blocked:pool_unavailable}',
       unblock_condition = $1,
       blocked_since = COALESCE(blocked_since, now())
 WHERE state = '{state:pending}'
   AND (blocked_reason IS NULL OR blocked_reason = '{blocked:pool_unavailable}')";

/// Take the pool block back off. Keyed on the reason, not on "blocked": the
/// pool coming back says nothing about a row waiting on an owner.
const CLEAR_POOL_BLOCK_SQL_TEMPLATE: &str = "\
UPDATE change_ledger
   SET blocked_reason = NULL, unblock_condition = NULL, blocked_since = NULL
 WHERE blocked_reason = '{blocked:pool_unavailable}'";

/// What the two writes above left on the rows: how many are still stamped, and
/// how long the oldest has been.
///
/// Counted over the outstanding rows only. A row that has left `pending` is no
/// longer in the queue the stamp is about -- whatever it still carries is the
/// clear's business, and counting it here would report work waiting that nobody
/// is owed. The age comes from `min(blocked_since)` and is `NULL` when nothing
/// matches, which the caller reads as "no wait" rather than as "waiting zero
/// seconds": `EXTRACT` over an empty aggregate is null, not zero, and that is
/// the distinction the pair exists to keep.
const POOL_WAIT_SQL_TEMPLATE: &str = "\
SELECT count(*) AS rows,
       CAST(EXTRACT(EPOCH FROM (now() - min(blocked_since))) AS BIGINT) AS oldest_seconds
  FROM change_ledger
 WHERE state = '{state:pending}'
   AND blocked_reason = '{blocked:pool_unavailable}'";

/// Append one dispatch pass's own reading.
///
/// Plain insert, no conflict clause: the row is an observation of a moment, and
/// a second pass is a second row. `observed_at` comes from the database clock in
/// the same statement, for the same reason a measurement's times do -- a pass
/// that stamped its own clock would be reporting a time it supplied.
const RECORD_DISPATCH_STATE_SQL: &str = "\
INSERT INTO change_dispatch_state (
    decision, pool_reading, pending, submitted, already, failed,
    dead_environment, held_back, rearmed, unmeasurable,
    resume_at_unix, evidenced_recovery_unix, quota_window_secs, sources_unread,
    window_allowance_tokens, window_spent_tokens, window_reserve_tokens, window_start_unix,
    delivered
) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)";

/// Refuse a reading whose identity or document does not fit its column.
///
/// Checked here rather than left to the database because the dialects disagree
/// about an over-long value: Postgres raises, and MySQL shortens it. A key that
/// was silently shortened would land on a different change's row, and the
/// collision is invisible in the stored row -- the two would simply be one row,
/// and one of them would never be measured.
fn check_fits(what: &str, value: &str, max: usize) -> Result<(), String> {
    let width = value.chars().count();
    if width > max {
        return Err(format!(
            "{what} is {width} characters, over the {max} the column holds"
        ));
    }
    Ok(())
}

/// Every reading is checked before it is written, wherever it came from, so a
/// queued declaration and a direct write are held to the same width.
fn check_reading(reading: &ChangeReading) -> Result<(), String> {
    check_fits("kind", &reading.identity.kind, KIND_MAX)?;
    check_fits("scope", &reading.identity.scope, SCOPE_MAX)?;
    check_fits("literal", &reading.identity.literal, LITERAL_MAX)?;
    check_fits("source document", &reading.source.doc, DOC_MAX)
}

/// Refuse a measurement whose state and reasons do not agree.
///
/// There are two reasons a measurement can carry, and both are about *why the
/// row is still owed*: `retire_reason` says the census judges the identity one
/// the account should not hold, `unsettled_reason` says the pass could not read
/// the row. Neither is a statement that the change is in the tree, so neither may
/// ride on a `landed` row -- a landed row carrying "could not measure" would make
/// the two readings indistinguishable at every column. A row carrying both is
/// refused for the same reason: they are two different claims about the same row,
/// and the account cannot be making both at once.
///
/// [`ChangeMeasurement::retired`] and [`ChangeMeasurement::undecided`] cannot be
/// built without their reason; the half this catches is the other direction -- a
/// reason left on a measurement of another state, which the enum no longer has a
/// state to describe. Checked here as well as constrained in the schema because
/// the coupling is a rule the store relies on, and a rule that lives only in a
/// dialect's CHECK is one the other dialect runs without.
fn check_measurement(m: &ChangeMeasurement) -> Result<(), String> {
    if m.state == ChangeState::Landed {
        if let Some(reason) = m.retire_reason {
            return Err(format!(
                "a landed measurement carries the retire reason {}, which says the row is \
                 still the account's to decide -- not that the change is in the tree",
                reason.as_str()
            ));
        }
        if let Some(reason) = m.unsettled_reason.as_deref() {
            return Err(format!(
                "a landed measurement carries the unsettled reason {reason}, which says the \
                 row could not be read -- a reading that could not be taken cannot land it"
            ));
        }
    }
    if m.retire_reason.is_some() && m.unsettled_reason.is_some() {
        return Err(
            "a measurement carries both a retire reason and an unsettled reason: one row \
             cannot be both judged out of the account and unread in the same pass"
                .to_string(),
        );
    }
    Ok(())
}

/// Queue a declaration, or leave the one already queued for this change and
/// document exactly as it is.
///
/// `DO NOTHING` rather than an update: a declaration is one reading of one
/// document, so a document that wants to say something different about a change
/// withdraws its declaration and makes a new one. Updating in place would make
/// "what this document asked for" a value that changes without the document
/// changing, which is the same merge the reading path refuses.
///
/// The withdrawal that rule depends on is real and lives on the producer side --
/// it deletes exactly the keys it is handed, so re-declaring is a fresh insert
/// rather than a conflict this clause has to resolve. What the account kept doing
/// was narrower and is fixed where it happened: the corrected declaration reached
/// the ledger and the ledger went on citing the verdict the document made first,
/// because the reading path kept a cited document's entry as it was. See
/// [`RECORD_READING_SQL_TEMPLATE`].
const DECLARE_SQL: &str = "\
INSERT INTO change_ledger_declared (kind, scope, literal, doc, title, assertion, verdict, priority, block)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
ON CONFLICT (kind, scope, literal, doc) DO NOTHING";

/// The declarations one fold takes, oldest first, claimed as they are read.
///
/// The identity parts break ties on `declared_at` because a batch queued in one
/// statement shares a timestamp, and without the tiebreak which of them a
/// half-full fold takes would follow whatever order the scan returned -- a
/// different set on the next run, and a different one again on the other
/// dialect.
///
/// `FOR UPDATE SKIP LOCKED` is what makes this a claim rather than a look.
/// `folded_at IS NULL` is not a reservation: two folders reading it at once both
/// match the same rows, and the writes each of them makes are separate orderings
/// of the same batch. A document that corrects what it declares re-queues the
/// declaration, so the same key can carry two readings of two different texts --
/// and the slower folder can then write the older reading over the newer one,
/// mark the row folded, and leave the account citing what the document said
/// before it was corrected, with every reading green. Locking the rows inside
/// the transaction that writes and marks them makes the second folder skip them
/// instead: it takes the declarations the first one did not, and the pass that
/// comes after takes whatever is still unfolded.
const FOLD_SELECT_SQL: &str = "\
SELECT kind, scope, literal, doc, title, assertion, verdict, priority, block
FROM change_ledger_declared
WHERE folded_at IS NULL
ORDER BY declared_at ASC, kind ASC, scope ASC, literal ASC, doc ASC
LIMIT $1
FOR UPDATE SKIP LOCKED";

/// Mark one declaration folded, and only if it is still unfolded.
///
/// The `folded_at IS NULL` guard is what keeps the stamp a statement about this
/// fold rather than an overwrite: it can be run again without moving a time that
/// an earlier fold set.
const FOLD_MARK_SQL: &str = "\
UPDATE change_ledger_declared SET folded_at = now()
WHERE folded_at IS NULL AND kind = $1 AND scope = $2 AND literal = $3 AND doc = $4";

const PENDING_SQL: &str =
    "SELECT count(*) AS n FROM change_ledger_declared WHERE folded_at IS NULL";

const PENDING_ROWS_SQL: &str = "\
SELECT kind, scope, literal, doc, title, assertion, verdict, priority, block
FROM change_ledger_declared
WHERE folded_at IS NULL
ORDER BY declared_at ASC, kind ASC, scope ASC, literal ASC, doc ASC
LIMIT $1";

/// Which of the revisions a caller asks about the account carries, by the
/// twelve-character prefix both sides are compared on.
///
/// The two arms are the two ways a revision can be the account's: a landing wrote
/// it back (`delivered_rev`), or a document named the commit as its source
/// (`git:<rev>` in `sources`). Left-joining one arm into the other would drop a
/// revision whose only record is a declaration, which is exactly the kind this
/// reading exists to count -- the commits the pipeline did not land.
///
/// The caller's list bounds the read. Without it the statement would return every
/// revision the account has ever recorded, every pass, to answer about one window.
const CLAIMED_REVISIONS_SQL: &str = "\
WITH known AS (
    SELECT left(delivered_rev, 12) AS rev
      FROM change_ledger
     WHERE delivered_rev IS NOT NULL AND delivered_rev <> ''
    UNION
    SELECT left(substr(s.doc, 5), 12) AS rev
      FROM change_ledger_sources s
     WHERE s.doc LIKE 'git:%'
)
SELECT DISTINCT rev FROM known WHERE rev = ANY($1::text[])";

/// The retirements one fold takes, oldest first.
///
/// The identity breaks ties on `declared_at` for the same reason the declaration
/// fold does: a batch written in one statement shares a timestamp, and without the
/// tiebreak which of them a half-full fold takes would follow the scan order,
/// which differs between runs and between dialects.
const FOLD_RETIRE_SELECT_SQL: &str = "\
SELECT kind, scope, literal, reason
FROM change_ledger_retired
WHERE folded_at IS NULL
ORDER BY declared_at ASC, kind ASC, scope ASC, literal ASC
LIMIT $1";

/// Mark one retirement folded, and only if it is still unfolded. The guard makes
/// the stamp a statement about this fold rather than an overwrite, so a re-run
/// does not move a time an earlier fold set -- the same rule the declaration
/// fold's mark follows.
const FOLD_RETIRE_MARK_SQL: &str = "\
UPDATE change_ledger_retired SET folded_at = now()
WHERE folded_at IS NULL AND kind = $1 AND scope = $2 AND literal = $3";

/// A stored state name, back into its variant.
///
/// `None` stays `None`: the event table uses NULL for "entered", which is a step
/// in the story rather than a missing value, so it must not be manufactured into
/// a state on the way out.
fn parse_state(name: Option<String>) -> SFResult<Option<ChangeState>> {
    match name {
        None => Ok(None),
        Some(name) => name
            .parse::<ChangeState>()
            .map(Some)
            .map_err(|e| SFError::Database(format!("event state {name}: {e}"))),
    }
}

const PENDING_RETIRE_SQL: &str =
    "SELECT count(*) AS n FROM change_ledger_retired WHERE folded_at IS NULL";

/// Queue a re-measurement, and revive one that was already folded.
///
/// A folded request is a question that was answered: the row was measured under
/// the rule the requester read, and the answer is on the row. A later request is
/// then a new question, because a rule corrected once can be corrected again --
/// so the conflict clause clears the stamp rather than dropping the request. The
/// alternative, `DO NOTHING`, would make each identity's first correction its
/// last, and the second correction would be silently absorbed.
///
/// Reviving an *unfolded* request only moves its timestamp and who asked. That is
/// the same request either way, and a writer that saw it once and has not
/// stamped it yet will see it again.
const REQUEST_REMEASURE_SQL: &str = "\
INSERT INTO change_ledger_remeasure (kind, scope, literal, source)
VALUES ($1, $2, $3, $4)
ON CONFLICT (kind, scope, literal) DO UPDATE SET
    source = EXCLUDED.source,
    declared_at = now(),
    folded_at = NULL";

/// The requests one fold takes, oldest first, with the identity parts breaking
/// the tie the way the other two intakes do -- a batch queued in one statement
/// shares a timestamp, and without the tiebreak a half-full fold would take a
/// different subset on the next run.
const PENDING_REMEASURE_SQL: &str = "\
SELECT kind, scope, literal
FROM change_ledger_remeasure
WHERE folded_at IS NULL
ORDER BY declared_at ASC, kind ASC, scope ASC, literal ASC
LIMIT $1";

/// Mark one request folded, and only if it is still unfolded, so a re-run does
/// not move a time an earlier fold set.
const MARK_REMEASURED_SQL: &str = "\
UPDATE change_ledger_remeasure SET folded_at = now()
WHERE folded_at IS NULL AND kind = $1 AND scope = $2 AND literal = $3";

/// What the intake is holding, in one row: the count, and the age of the oldest
/// request as whole seconds since it was declared.
///
/// `min(declared_at)` over an empty set is NULL and `EXTRACT` carries that
/// through, so an empty queue reads as "no age" rather than as the age of the
/// epoch -- the difference a reader acts on is whether there is anything waiting
/// at all, and a `0` here would be indistinguishable from a request declared a
/// second ago.
const REMEASURE_BACKLOG_SQL: &str = "\
SELECT count(*) AS pending,
       CAST(EXTRACT(EPOCH FROM (now() - min(declared_at))) AS BIGINT) AS oldest_seconds
FROM change_ledger_remeasure
WHERE folded_at IS NULL";

/// Write one reading into the account, on whatever executor the caller has.
///
/// Takes an executor rather than the pool because the fold writes inside the
/// transaction that claimed the declaration: a version bound to the pool could
/// only be called outside it, and the claim is worth nothing if the write it
/// guards has already been committed or has yet to start.
async fn write_reading(
    conn: &mut sqlx::PgConnection,
    reading: &ChangeReading,
    first_seen_rev: Option<&str>,
) -> SFResult<()> {
    sqlx::query(&fill_vocabulary(RECORD_READING_SQL_TEMPLATE))
        .bind(&reading.identity.kind)
        .bind(&reading.identity.scope)
        .bind(&reading.identity.literal)
        .bind(&reading.title)
        .bind(&reading.assertion)
        .bind(&reading.source.doc)
        .bind(&reading.source.verdict)
        .bind(reading.source.priority.as_str())
        .bind(reading.source.block.as_str())
        .bind(first_seen_rev)
        .bind(&reading.identity.task_id)
        .execute(&mut *conn)
        .await
        .map_err(|e| {
            SFError::Database(format!(
                "record reading for {}: {e}",
                reading.identity.as_key()
            ))
        })?;
    // 两列排序值在同一条事务里重算：它们是 069／087 的生成列，表达式读的是
    // `sources`，而那一列已经搬进引用表——生成列不能引用别的表，所以这一次
    // 重算必须有人写。写引用的路径只有这一条，所以「有人」只有这一个地方。
    sqlx::query(RECOUNT_SQL)
        .bind(&reading.identity.kind)
        .bind(&reading.identity.scope)
        .bind(&reading.identity.literal)
        .execute(&mut *conn)
        .await
        .map_err(|e| {
            SFError::Database(format!(
                "recount the citations of {}: {e}",
                reading.identity.as_key()
            ))
        })?;
    Ok(())
}

impl PostgresChangeLedgerStore {}

#[async_trait]
impl ChangeLedgerStore for PostgresChangeLedgerStore {
    async fn record_readings(
        &self,
        readings: &[ChangeReading],
        first_seen_rev: Option<&str>,
    ) -> SFResult<usize> {
        let mut stored = 0usize;
        for reading in readings {
            check_reading(reading).map_err(SFError::Validation)?;
            // 台账行、它的引用、以及从引用重算出的两个排序值，要么一起进库，要么
            // 一起不进：分开提交会留下一行「引用已写、排序值还是默认」的台账，而
            // 那正是取批次的顺序所读的两格。
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|e| SFError::Database(format!("begin a reading: {e}")))?;
            write_reading(&mut tx, reading, first_seen_rev).await?;
            tx.commit()
                .await
                .map_err(|e| SFError::Database(format!("commit a reading: {e}")))?;
            stored += 1;
        }
        Ok(stored)
    }

    async fn declare(&self, readings: &[ChangeReading]) -> SFResult<usize> {
        let mut queued = 0usize;
        for reading in readings {
            check_reading(reading).map_err(SFError::Validation)?;
            let outcome = sqlx::query(DECLARE_SQL)
                .bind(&reading.identity.kind)
                .bind(&reading.identity.scope)
                .bind(&reading.identity.literal)
                .bind(&reading.source.doc)
                .bind(&reading.title)
                .bind(&reading.assertion)
                .bind(&reading.source.verdict)
                .bind(reading.source.priority.as_str())
                .bind(reading.source.block.as_str())
                .execute(&self.pool)
                .await
                .map_err(|e| {
                    SFError::Database(format!("declare {}: {e}", reading.identity.as_key()))
                })?;
            // The conflict clause writes nothing, so a declaration already queued
            // contributes no row here. Counting the statement rather than the
            // batch is what makes "how many were newly queued" answerable.
            queued += outcome.rows_affected() as usize;
        }
        Ok(queued)
    }

    async fn fold_declarations(
        &self,
        limit: usize,
        first_seen_rev: Option<&str>,
    ) -> SFResult<usize> {
        // The whole fold rides in one transaction, and the read is inside it
        // rather than before it: the locks `FOLD_SELECT_SQL` takes are released
        // at commit, so a read outside the transaction would claim nothing.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| SFError::Database(format!("open the fold: {e}")))?;

        let rows = sqlx::query(FOLD_SELECT_SQL)
            .bind(limit as i64)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| SFError::Database(format!("read declarations to fold: {e}")))?;
        let readings: Vec<ChangeReading> = rows
            .iter()
            .map(|row| {
                let mut reading = Self::row_to_reading(row).map_err(SFError::Database)?;
                if reading.identity.task_id.is_none() {
                    let external = format!(
                        "{}:{}:{}:{}",
                        reading.identity.kind,
                        reading.identity.scope,
                        reading.identity.literal,
                        reading.source.doc
                    );
                    reading.identity.task_id = Some(format!(
                        "doc-declaration-{}",
                        cog_core::contract::change_ledger::stable_short_hash(&external)
                    ));
                }
                Ok(reading)
            })
            .collect::<SFResult<_>>()?;
        if readings.is_empty() {
            return Ok(0);
        }

        // The account first, the marks second. A fold that stops in between
        // leaves the declarations unfolded and repeats this work on the next
        // pass, which the reading path absorbs as an idempotent upsert; the
        // other order would drop the change instead, and nothing would say so.
        for reading in &readings {
            check_reading(reading).map_err(SFError::Validation)?;
            write_reading(&mut tx, reading, first_seen_rev).await?;
        }

        let mut folded = 0usize;
        for reading in &readings {
            sqlx::query(FOLD_MARK_SQL)
                .bind(&reading.identity.kind)
                .bind(&reading.identity.scope)
                .bind(&reading.identity.literal)
                .bind(&reading.source.doc)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    SFError::Database(format!(
                        "mark declaration folded for {}: {e}",
                        reading.identity.as_key()
                    ))
                })?;
            folded += 1;
        }

        tx.commit()
            .await
            .map_err(|e| SFError::Database(format!("commit the fold: {e}")))?;
        Ok(folded)
    }

    async fn fold_retirements(&self, limit: usize) -> SFResult<usize> {
        let rows = sqlx::query(FOLD_RETIRE_SELECT_SQL)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read retirements to fold: {e}")))?;

        // A retirement whose reason does not parse fails the fold rather than
        // being skipped: a dropped retirement is indistinguishable from one that
        // was never made, and the row it names would stay outstanding with nothing
        // to say it was meant to be gone.
        let mut retirements: Vec<(ChangeIdentity, RetireReason)> = Vec::with_capacity(rows.len());
        for row in &rows {
            let identity = ChangeIdentity::new(
                row.try_get::<String, _>("kind")
                    .map_err(|e| SFError::Database(format!("kind: {e}")))?,
                row.try_get::<String, _>("scope")
                    .map_err(|e| SFError::Database(format!("scope: {e}")))?,
                row.try_get::<String, _>("literal")
                    .map_err(|e| SFError::Database(format!("literal: {e}")))?,
            );
            let reason: String = row
                .try_get("reason")
                .map_err(|e| SFError::Database(format!("reason: {e}")))?;
            let reason = reason.parse::<RetireReason>().map_err(|e| {
                SFError::Database(format!("reason column holds {e} for {}", identity.as_key()))
            })?;
            retirements.push((identity, reason));
        }
        if retirements.is_empty() {
            return Ok(0);
        }

        // The account first, the marks second, for the reason the declaration fold
        // gives: a fold that stops in between repeats on the next pass, and
        // applying a retirement twice is applying it once, because the measurement
        // path writes the state rather than appending to it. The other order would
        // drop the retirement instead, and nothing would say so.
        for (identity, reason) in &retirements {
            self.apply_measurement(&ChangeMeasurement::retired(identity.clone(), *reason))
                .await?;
        }

        let mut folded = 0usize;
        for (identity, _) in &retirements {
            sqlx::query(FOLD_RETIRE_MARK_SQL)
                .bind(&identity.kind)
                .bind(&identity.scope)
                .bind(&identity.literal)
                .execute(&self.pool)
                .await
                .map_err(|e| {
                    SFError::Database(format!(
                        "mark retirement folded for {}: {e}",
                        identity.as_key()
                    ))
                })?;
            folded += 1;
        }
        Ok(folded)
    }

    async fn pending_declaration_rows(&self, limit: usize) -> SFResult<Vec<ChangeReading>> {
        let rows = sqlx::query(PENDING_ROWS_SQL)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read pending declarations: {e}")))?;
        rows.iter()
            .map(|row| Self::row_to_reading(row).map_err(SFError::Database))
            .collect()
    }

    async fn pending_declarations(&self) -> SFResult<u64> {
        let row = sqlx::query(PENDING_SQL)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("count pending declarations: {e}")))?;
        let n: i64 = row
            .try_get("n")
            .map_err(|e| SFError::Database(format!("pending count: {e}")))?;
        Ok(n.max(0) as u64)
    }

    async fn claimed_revisions(
        &self,
        revisions: &[String],
    ) -> SFResult<std::collections::HashSet<String>> {
        // Nothing asked about is not a read: an empty `ANY` would still cost a
        // scan on some planners, and the answer is the same either way.
        if revisions.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let rows = sqlx::query(CLAIMED_REVISIONS_SQL)
            .bind(revisions)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| {
                SFError::Database(format!("read the revisions the account carries: {e}"))
            })?;
        let mut claimed = std::collections::HashSet::with_capacity(rows.len());
        for row in rows {
            let rev: String = row
                .try_get("rev")
                .map_err(|e| SFError::Database(format!("claimed revision: {e}")))?;
            claimed.insert(rev);
        }
        Ok(claimed)
    }

    async fn pending_retirements(&self) -> SFResult<u64> {
        let row = sqlx::query(PENDING_RETIRE_SQL)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("count pending retirements: {e}")))?;
        let n: i64 = row
            .try_get("n")
            .map_err(|e| SFError::Database(format!("pending retirement count: {e}")))?;
        Ok(n.max(0) as u64)
    }

    async fn task_gap_projection_states(
        &self,
    ) -> SFResult<std::collections::HashMap<String, (ChangeState, Option<DateTime<Utc>>)>> {
        let rows = sqlx::query(
            "SELECT task_id, state, measured_at FROM change_ledger \
              WHERE kind = 'task' AND task_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("task projection states: {e}")))?;
        let mut states = std::collections::HashMap::with_capacity(rows.len());
        for row in rows {
            let task_id: Option<String> = row
                .try_get("task_id")
                .map_err(|e| SFError::Database(format!("task_id: {e}")))?;
            let Some(task_id) = task_id else {
                continue;
            };
            let state_text: String = row
                .try_get("state")
                .map_err(|e| SFError::Database(format!("state: {e}")))?;
            let state = parse_state(Some(state_text))?
                .ok_or_else(|| SFError::Database("task projection state is null".into()))?;
            let measured_at: Option<DateTime<Utc>> = row
                .try_get("measured_at")
                .map_err(|e| SFError::Database(format!("measured_at: {e}")))?;
            states.insert(task_id, (state, measured_at));
        }
        Ok(states)
    }

    async fn apply_measurement(&self, measurement: &ChangeMeasurement) -> SFResult<()> {
        check_measurement(measurement).map_err(SFError::Validation)?;
        sqlx::query(&fill_vocabulary(APPLY_MEASUREMENT_SQL_TEMPLATE))
            .bind(&measurement.identity.kind)
            .bind(&measurement.identity.scope)
            .bind(&measurement.identity.literal)
            .bind(measurement.state.as_str())
            .bind(&measurement.measured_rev)
            .bind(measurement.retire_reason.map(RetireReason::as_str))
            .bind(&measurement.unsettled_reason)
            .bind(&measurement.parent_observation)
            .bind(&measurement.identity.task_id)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                SFError::Database(format!(
                    "apply measurement for {}: {e}",
                    measurement.identity.as_key()
                ))
            })?;
        if let Some(events) = self.events.as_ref() {
            let mut event = cog_core::FactEvent::new(cog_core::EventPayload::ChangeJudged(
                cog_core::contract::event_change::ChangeJudgedFact {
                    kind: measurement.identity.kind.clone(),
                    change_scope: measurement.identity.scope.clone(),
                    literal: measurement.identity.literal.clone(),
                    state: measurement.state.as_str().to_string(),
                    measured_rev: measurement.measured_rev.clone(),
                    retire_reason: measurement.retire_reason.map(|r| r.as_str().to_string()),
                    unsettled_reason: measurement.unsettled_reason.clone(),
                    parent_observation: measurement.parent_observation.clone(),
                    task_id: measurement.identity.task_id.clone(),
                },
            ));
            event.at = Some(chrono::Utc::now());
            events
                .append(event)
                .await
                .map_err(|e| SFError::Database(format!("change judged fact: {e}")))?;
        }
        Ok(())
    }

    async fn outstanding(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        // What holds the line leads. A change a commit delivered while the
        // account still owes it is carrying a claim the tree has not confirmed,
        // and every row measured at that revision is standing on it; no band
        // can outrank it, because a band is what a document asked for and this
        // is what is actually in the way. It is a term of the order rather than
        // a stored band for the reason the contract gives: the moment the claim
        // becomes true the state moves and the term answers false.
        //
        // The band follows, because the bound is what makes the order matter: a
        // caller takes a slice, and a slice ordered only by staleness hands this
        // pass whatever has waited longest, which is all of it equally. A row a
        // document asked for at P0 and one nobody prioritised would then compete
        // for the same slot on the same rule, and with thousands of unstated
        // rows the urgent one is reached only by luck of insertion order.
        //
        // Within a band, rows nothing has measured sort first: an unmeasured row
        // is the least known, not the freshest, and ordering it by insertion
        // would put every newly read change ahead of one that has waited for a
        // measurement. A row that was just measured goes to the back of its own
        // band, so the per-band rotation is the same one the staleness key gave
        // the whole set.
        //
        // That order does not rotate the rows below the band it stops agreeing
        // with, and the bound is what turns that into a starvation: a slice of
        // the band order is a prefix, so a banded set at least as large as the
        // batch takes every slot on every pass and whatever sits behind it is
        // never reached. Measured on the live ledger when 229 rows held a band
        // and the batch was 200: the batch carried none of the eleven rows no
        // pass had ever measured, and had carried none in the three hours since
        // the bands were folded. Reading the count of unstated rows makes that
        // visible; it does not make it stop.
        //
        // So the bound is split: half of it is the stalest rows the set holds,
        // band not consulted, and the rest is filled from the band order over
        // what the first half did not take. The first half is what makes this a
        // rotation at every size -- any outstanding row is reached within
        // `ceil(outstanding / (limit / 2))` passes, a number about the set rather
        // than about the bands inside it -- and the second keeps urgency where
        // the two disagree, because an urgent row is asked again long before the
        // oldest row of a set of thousands is due.
        //
        // The two halves partition rather than overlap, and that is what keeps
        // the slice exactly the caller's bound: taken as two independent prefixes
        // they would return fewer rows than asked whenever a row is both banded
        // and stale, and a caller that asks for the whole set would get less than
        // the whole set -- which is how the hand-over reads, and it must keep the
        // band order, because that order decides which of the owed rows this pass
        // pays for.
        //
        // Two exclusions, and they are not the same rule. `landed` rows are out
        // because the account says their question is answered. Rows the census
        // judged out of the account are still `pending` -- the work is still
        // owed, and every census counts them -- but asking the tree again cannot
        // change anything: the identity is a fixture, or has been superseded, or
        // names a surface no look can reach. Handing one back to the tree would
        // overwrite the reason with the same absent reading every pass, which is
        // the judgement dissolving into noise. The two reads that can falsify a
        // judgement (`retired_surface_moved` and `retired_answered_elsewhere`)
        // ask their question directly, and the re-measurement queue is the third
        // way back, so this exclusion has a door.
        // `landed` is terminal, and this exclusion is where the account says so:
        // a row it stops answering is a row no later pass is handed to measure,
        // so a criterion corrected afterwards never reaches the rows that landed
        // under the old one. A criterion revision is a property of the
        // (identity, revision) pair: re-pointing it declares a fresh change rather
        // than re-reading the old row, and the rows landed under the old criterion
        // stay landed. Read the other way round they look like a backlog this
        // queue forgot, and a pass that reopened them would be moving state on a
        // reading rather than on a measurement -- which the state column is not
        //
        // Both orderings end on the identity, and that is not decoration. Every
        // row a fold writes in one transaction shares one `now()`, so a batch of
        // declarations arrives at a single `first_seen_at`; two rows in the same
        // band therefore tie on every key above. A tie left to the planner is an
        // order that can differ between two reads of an unchanged set, which for
        // a caller that pages through the queue shows up as work that is owed
        // twice or skipped, and for the account it is a ranking that cannot be
        // reproduced. Measured 2026-10-28: the read handed back `/quiet,
        // /urgent, /unstated` where the same rows had been `/quiet, /unstated,
        // /urgent` minutes earlier, reding a test on two revisions that changed
        // nothing in this crate.
        Self::entries(
            sqlx::query(&read_sql(
                "FROM (\
                     SELECT ranked.*, \
                            row_number() OVER (\
                                PARTITION BY (ranked.by_age <= $2::bigint) \
                                ORDER BY ranked.by_band) AS of_rest \
                       FROM (\
                             SELECT l.*, \
                                    row_number() OVER (\
                                        ORDER BY l.measured_at ASC NULLS FIRST, \
                                                 l.first_seen_at ASC, \
                                                 l.kind ASC, l.scope ASC, l.literal ASC) AS by_age, \
                                    row_number() OVER (\
                                        ORDER BY (l.delivered_rev IS NOT NULL) DESC, \
                                                 l.priority_rank DESC, \
                                                 l.measured_at ASC NULLS FIRST, \
                                                 l.first_seen_at ASC, \
                                                 l.kind ASC, l.scope ASC, l.literal ASC) AS by_band \
                               FROM change_ledger l \
                              WHERE l.state = '{state:pending}' \
                                AND l.retire_reason IS NULL \
                                AND l.kind <> 'task'\
                       ) ranked \
                 ) l \
                 WHERE l.by_age <= $2::bigint \
                    OR l.of_rest <= $1::bigint - $2::bigint \
                 ORDER BY l.by_band",
            ))
            .bind(limit as i64)
            .bind((limit / 2) as i64)
            .fetch_all(&self.pool)
            .await,
        )
    }

    async fn events(
        &self,
        identity: &ChangeIdentity,
        limit: usize,
    ) -> SFResult<Vec<ChangeLedgerEvent>> {
        // Newest first, and the id breaks ties: two moves recorded inside the
        // same clock tick are still ordered by the order they were written, and
        // `observed_at` alone would leave their order to the plan.
        let rows = sqlx::query(
            "SELECT observed_at, from_state, to_state, measured_rev, retire_reason, \
                    unsettled_reason \
               FROM change_ledger_event \
              WHERE kind = $1 AND scope = $2 AND literal = $3 \
              ORDER BY observed_at DESC, id DESC \
              LIMIT $4",
        )
        .bind(&identity.kind)
        .bind(&identity.scope)
        .bind(&identity.literal)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("events for {}: {e}", identity.as_key())))?;

        let mut events = Vec::with_capacity(rows.len());
        for row in rows {
            let from_state: Option<String> = row
                .try_get("from_state")
                .map_err(|e| SFError::Database(format!("event from_state: {e}")))?;
            let to_state: String = row
                .try_get("to_state")
                .map_err(|e| SFError::Database(format!("event to_state: {e}")))?;
            let retire_reason: Option<String> = row
                .try_get("retire_reason")
                .map_err(|e| SFError::Database(format!("event retire_reason: {e}")))?;
            events.push(ChangeLedgerEvent {
                observed_at: row
                    .try_get("observed_at")
                    .map_err(|e| SFError::Database(format!("event observed_at: {e}")))?,
                from_state: parse_state(from_state)?,
                // The column does not admit NULL, so a parse failure here is a
                // value nothing wrote through the store -- a hand edit or a
                // migration. Refusing beats folding it into `undecided`, which
                // would read as "nothing has looked".
                to_state: parse_state(Some(to_state.clone()))?.ok_or_else(|| {
                    SFError::Database(format!("event to_state is NULL: {to_state}"))
                })?,
                measured_rev: row
                    .try_get("measured_rev")
                    .map_err(|e| SFError::Database(format!("event measured_rev: {e}")))?,
                retire_reason: match retire_reason {
                    None => None,
                    Some(name) => Some(name.parse::<RetireReason>().map_err(|e| {
                        SFError::Database(format!("event retire_reason {name}: {e}"))
                    })?),
                },
                unsettled_reason: row
                    .try_get("unsettled_reason")
                    .map_err(|e| SFError::Database(format!("event unsettled_reason: {e}")))?,
            });
        }
        Ok(events)
    }

    async fn owed_by_band(&self) -> SFResult<Vec<(ChangePriority, usize)>> {
        // Counted by the rank column the reads are ordered by, so the two answer
        // about the same rows by construction rather than by both spelling the
        // outstanding predicate: a band that has rows in the order has them in
        // this count.
        //
        // Ranks the account does not know are folded into `unstated` here rather
        // than dropped, which is the same direction the generated column takes
        // them: a count that vanished would make the five cells stop adding up to
        // the owed set, and that sum is a reader's only check on the split.
        let owed_by_band_sql = fill_vocabulary(
            "SELECT priority_rank, count(*) FROM change_ledger \
             WHERE state = '{state:pending}' \
             GROUP BY priority_rank",
        );
        let counted: Vec<(i16, i64)> = sqlx::query_as(&owed_by_band_sql)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("count the owed set by band: {e}")))?;
        Ok(ChangePriority::ALL
            .into_iter()
            .map(|band| {
                let rank = i16::from(band.rank());
                let rows = counted
                    .iter()
                    .filter(|(found, _)| {
                        // Unknown ranks read as `unstated`, exactly as the
                        // generated column scores them.
                        if rank == 0 {
                            *found <= 0
                        } else {
                            *found == rank
                        }
                    })
                    .map(|(_, count)| usize::try_from(*count).unwrap_or(usize::MAX))
                    .sum();
                (band, rows)
            })
            .collect())
    }

    async fn landed_due(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        // The mirror of `outstanding`: the one state that call excludes, read
        // alone. Kept as its own statement rather than a parameter, because the
        // two reads answer two questions and their bounds are set by two
        // different callers -- a bound wide enough to sweep the work would put a
        // day-old landed row at the head of this one.
        Self::entries(
            sqlx::query(&read_sql(
                "FROM change_ledger l \
                 WHERE l.state = '{state:landed}' \
                   AND l.kind <> 'task' \
                 ORDER BY measured_at ASC NULLS FIRST, first_seen_at ASC \
                 LIMIT $1",
            ))
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await,
        )
    }

    async fn landed_at_revision(
        &self,
        limit: usize,
    ) -> SFResult<Vec<(ChangeIdentity, Option<String>)>> {
        // The landing revision comes from the event log, not from the row:
        // `measured_rev` is moved to today's revision by every re-check, and the
        // caller compares this revision against the image the workloads run --
        // which is always at least one rollout behind the tree a re-check reads.
        // Asked of the row it answered "not in the image" for changes that had
        // been in the image for days.
        //
        // `LEFT JOIN LATERAL` rather than a plain join, because a landing that
        // predates the event log has no landing revision at all: dropping it
        // would make an unreadable history read as a landed row that is in
        // effect, and the caller counts `NULL` apart from both sides.
        let rows = sqlx::query(&fill_vocabulary(
            "SELECT c.kind, c.scope, c.literal, l.measured_rev \
             FROM change_ledger c \
             LEFT JOIN LATERAL ( \
                 SELECT e.measured_rev FROM change_ledger_event e \
                 WHERE e.kind = c.kind AND e.scope = c.scope AND e.literal = c.literal \
                   AND e.to_state = '{state:landed}' AND e.measured_rev IS NOT NULL \
                 ORDER BY e.observed_at ASC, e.id ASC LIMIT 1 \
             ) l ON TRUE \
             WHERE c.state = '{state:landed}' \
               AND c.kind <> 'task' \
             ORDER BY c.measured_at ASC NULLS FIRST, c.first_seen_at ASC \
             LIMIT $1",
        ))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        rows.iter()
            .map(|row| {
                Ok((
                    ChangeIdentity::new(
                        row.try_get::<String, _>("kind")
                            .map_err(|e| SFError::Database(format!("kind: {e}")))?,
                        row.try_get::<String, _>("scope")
                            .map_err(|e| SFError::Database(format!("scope: {e}")))?,
                        row.try_get::<String, _>("literal")
                            .map_err(|e| SFError::Database(format!("literal: {e}")))?,
                    ),
                    row.try_get::<Option<String>, _>("measured_rev")
                        .map_err(|e| SFError::Database(format!("measured_rev: {e}")))?,
                ))
            })
            .collect()
    }

    async fn landed_touching(
        &self,
        paths: &[String],
        limit: usize,
    ) -> SFResult<Vec<ChangeLedgerRow>> {
        // Matched in the query rather than by reading the landed set and
        // filtering it here: that set is in the thousands and this read runs on
        // a pass timer, while the paths one revision touched are tens. The scope
        // is normalized before the comparison because the account holds several
        // spellings of the same location (`crates`, `crates/`, `./crates`), and a
        // comparison that did not fold them would answer "untouched" for rows
        // written in the other spelling -- exactly the rows a sweep is too slow
        // to notice in time.
        //
        // `unnest` on one array binds one parameter regardless of how many paths
        // a revision touched, which is what keeps a wide commit from making the
        // statement's parameter count depend on the tree.
        Self::entries(
            sqlx::query(&read_sql(
                "FROM change_ledger l \
                 CROSS JOIN LATERAL ( \
                     SELECT rtrim(regexp_replace(l.scope, '^\\./', ''), '/') AS s \
                 ) n \
                 WHERE l.state = '{state:landed}' AND ( \
                     n.s = '' OR n.s = '.' OR EXISTS ( \
                         SELECT 1 FROM unnest($1::text[]) AS p(path) \
                         WHERE p.path = n.s OR p.path LIKE n.s || '/%' \
                     ) \
                 ) \
                 ORDER BY l.measured_at ASC NULLS FIRST, l.first_seen_at ASC \
                 LIMIT $2",
            ))
            .bind(paths.to_vec())
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await,
        )
    }

    async fn landed_awaiting_parent_observation(
        &self,
        limit: usize,
    ) -> SFResult<Vec<(ChangeIdentity, String)>> {
        // The revision asked for is the *first* transition into `landed`, not
        // the row's `measured_rev`: a landed row is re-checked on a timer, and
        // the re-check moves `measured_rev` to today's revision while the event
        // log keeps the landing. The event is also the only record of a landing
        // that survives a reopen and a second landing under the same identity.
        //
        // Rows with no such event are not returned at all: their landing
        // predates the event log, and `measured_rev` is the only revision they
        // carry, which after any re-check is a revision their check was *not*
        // done at. Those rows stay `unmeasured`, which is the truth about them.
        let rows = sqlx::query(&fill_vocabulary(
            "SELECT c.kind, c.scope, c.literal, l.measured_rev \
             FROM change_ledger c \
             JOIN LATERAL ( \
                 SELECT e.measured_rev FROM change_ledger_event e \
                 WHERE e.kind = c.kind AND e.scope = c.scope AND e.literal = c.literal \
                   AND e.to_state = '{state:landed}' AND e.measured_rev IS NOT NULL \
                 ORDER BY e.observed_at ASC, e.id ASC LIMIT 1 \
             ) l ON TRUE \
             WHERE c.state = '{state:landed}' AND c.parent_observation IS NULL \
             ORDER BY c.measured_at ASC NULLS FIRST, c.first_seen_at ASC \
             LIMIT $1",
        ))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        rows.iter()
            .map(|row| {
                Ok((
                    ChangeIdentity::new(
                        row.try_get::<String, _>("kind")
                            .map_err(|e| SFError::Database(format!("kind: {e}")))?,
                        row.try_get::<String, _>("scope")
                            .map_err(|e| SFError::Database(format!("scope: {e}")))?,
                        row.try_get::<String, _>("literal")
                            .map_err(|e| SFError::Database(format!("literal: {e}")))?,
                    ),
                    row.try_get::<String, _>("measured_rev")
                        .map_err(|e| SFError::Database(format!("measured_rev: {e}")))?,
                ))
            })
            .collect()
    }

    async fn record_parent_observation(
        &self,
        identity: &ChangeIdentity,
        observation: &str,
    ) -> SFResult<bool> {
        // 这一格是测量读数，不是声明：只写表不落事实的话，流重建不出来，下一次重折
        // 会把它抹成 NULL。实测 2026-12-09：账上 2,111 格这样得来的现场，流里一格都
        // 没有。所以写入与判决走同一道门——改表的同时落一条 `change_judged`，状态和
        // 测量格取这一行现在说的（这次写入不动状态）。
        let row: Option<(String, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
            "UPDATE change_ledger SET parent_observation = $4 \
                 WHERE kind = $1 AND scope = $2 AND literal = $3 \
                   AND parent_observation IS NULL \
                 RETURNING state, measured_rev, retire_reason::text, unsettled_reason",
        )
        .bind(&identity.kind)
        .bind(&identity.scope)
        .bind(&identity.literal)
        .bind(observation)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        let Some((state, measured_rev, retire_reason, unsettled_reason)) = row else {
            return Ok(false);
        };
        if let Some(events) = self.events.as_ref() {
            let mut event = cog_core::FactEvent::new(cog_core::EventPayload::ChangeJudged(
                cog_core::contract::event_change::ChangeJudgedFact {
                    kind: identity.kind.clone(),
                    change_scope: identity.scope.clone(),
                    literal: identity.literal.clone(),
                    state,
                    measured_rev,
                    retire_reason,
                    unsettled_reason,
                    parent_observation: Some(observation.to_string()),
                    task_id: identity.task_id.clone(),
                },
            ));
            event.at = Some(chrono::Utc::now());
            events
                .append(event)
                .await
                .map_err(|e| SFError::Database(format!("parent observation fact: {e}")))?;
        }
        Ok(true)
    }

    async fn retired_surface_moved(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        // The only read that can reach a retired row, and it exists because a
        // retirement is about the history while the row's truth is about the
        // tree that follows it. `outstanding` excludes `retired` on the ground
        // that its question is answered; a scope the tree brings back makes that
        // ground false, and no other statement would ever look again.
        //
        // Only `surface_moved`: a `fixture` or `superseded` retirement does not
        // come back when a path does, and `out_of_scope` returns through its own
        // door -- the tree being mounted is a fact about the ledger's owner, not
        // about a commit, so re-asking it here would measure it against a tree
        // that cannot answer for it either.
        //
        // Ordered by `retired_at` rather than by `measured_at`: a retirement is
        // written once with the revision the scope exited, and a recheck that
        // found the scope still gone writes nothing, so no timestamp on these
        // rows advances. An order by anything else would leave a bounded caller
        // re-reading the same head of the set.
        Self::entries(
            sqlx::query(&read_sql(
                "FROM change_ledger l \
                 WHERE l.retire_reason = '{reason:surface_moved}' \
                 ORDER BY retired_at ASC NULLS FIRST, first_seen_at ASC \
                 LIMIT $1",
            ))
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await,
        )
    }

    async fn retired_answered_elsewhere(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        // The same shape as `retired_surface_moved` and for the same reason: a
        // retirement this account wrote is a statement about a moment, and the
        // fact that made it true can stop being true. For these rows the fact is
        // the other account's, so whether it still holds is the caller's to ask
        // -- this read only finds them.
        //
        // Ordered by `retired_at`: a retirement that still holds has no
        // measurement to advance, so nothing else in this order moves.
        Self::entries(
            sqlx::query(&read_sql(
                "FROM change_ledger l \
                 WHERE l.retire_reason = '{reason:answered_elsewhere}' \
                 ORDER BY retired_at ASC NULLS FIRST, first_seen_at ASC \
                 LIMIT $1",
            ))
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await,
        )
    }

    async fn request_remeasurement(&self, identity: &ChangeIdentity, source: &str) -> SFResult<()> {
        sqlx::query(REQUEST_REMEASURE_SQL)
            .bind(&identity.kind)
            .bind(&identity.scope)
            .bind(&identity.literal)
            .bind(source)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                SFError::Database(format!(
                    "request remeasurement for {}: {e}",
                    identity.as_key()
                ))
            })?;
        Ok(())
    }

    async fn pending_remeasurements(&self, limit: usize) -> SFResult<Vec<ChangeIdentity>> {
        let rows = sqlx::query(PENDING_REMEASURE_SQL)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read remeasurement requests: {e}")))?;
        rows.iter()
            .map(|row| {
                Ok(ChangeIdentity::new(
                    row.try_get::<String, _>("kind")
                        .map_err(|e| SFError::Database(format!("kind: {e}")))?,
                    row.try_get::<String, _>("scope")
                        .map_err(|e| SFError::Database(format!("scope: {e}")))?,
                    row.try_get::<String, _>("literal")
                        .map_err(|e| SFError::Database(format!("literal: {e}")))?,
                ))
            })
            .collect()
    }

    async fn mark_remeasured(&self, identity: &ChangeIdentity) -> SFResult<()> {
        sqlx::query(MARK_REMEASURED_SQL)
            .bind(&identity.kind)
            .bind(&identity.scope)
            .bind(&identity.literal)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                SFError::Database(format!("mark remeasured {}: {e}", identity.as_key()))
            })?;
        Ok(())
    }

    async fn remeasurement_backlog(&self) -> SFResult<RemeasureBacklog> {
        let row = sqlx::query(REMEASURE_BACKLOG_SQL)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read remeasurement backlog: {e}")))?;
        let pending = row
            .try_get::<i64, _>("pending")
            .map_err(|e| SFError::Database(format!("pending: {e}")))?;
        let oldest = row
            .try_get::<Option<i64>, _>("oldest_seconds")
            .map_err(|e| SFError::Database(format!("oldest_seconds: {e}")))?;
        Ok(RemeasureBacklog {
            pending: pending.max(0) as u64,
            // A negative age is a clock that moved backwards between the write
            // and the read; counting it as "waiting zero seconds" is the honest
            // half of a number nobody can act on, and it keeps the reading out
            // of the unsigned type's panic path.
            oldest_seconds: oldest.map(|s| s.max(0) as u64),
        })
    }

    async fn record_reopen(&self, reopen: &ChangeReopen) -> SFResult<()> {
        sqlx::query(RECORD_REOPEN_SQL)
            .bind(&reopen.identity.kind)
            .bind(&reopen.identity.scope)
            .bind(&reopen.identity.literal)
            .bind(reopen.was_landed_at)
            .bind(&reopen.measured_rev)
            .bind(reopen.scope_present)
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("record reopen: {e}")))?;
        Ok(())
    }

    async fn record_delivery(&self, identity: &ChangeIdentity, rev: &str) -> SFResult<()> {
        sqlx::query(RECORD_DELIVERY_SQL)
            .bind(&identity.kind)
            .bind(&identity.scope)
            .bind(&identity.literal)
            .bind(rev)
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("record delivery: {e}")))?;
        if let Some(events) = self.events.as_ref() {
            let mut event = cog_core::FactEvent::new(cog_core::EventPayload::ChangeDelivered(
                cog_core::contract::event_change::ChangeDeliveredFact {
                    kind: identity.kind.clone(),
                    change_scope: identity.scope.clone(),
                    literal: identity.literal.clone(),
                    rev: rev.to_string(),
                },
            ));
            event.at = Some(chrono::Utc::now());
            events
                .append(event)
                .await
                .map_err(|e| SFError::Database(format!("change delivered fact: {e}")))?;
        }
        Ok(())
    }

    async fn stamp_pool_block(&self, unblock_condition: &str) -> SFResult<u64> {
        let result = sqlx::query(&fill_vocabulary(STAMP_POOL_BLOCK_SQL_TEMPLATE))
            .bind(unblock_condition)
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("stamp pool block: {e}")))?;
        Ok(result.rows_affected())
    }

    async fn clear_pool_block(&self) -> SFResult<u64> {
        let result = sqlx::query(&fill_vocabulary(CLEAR_POOL_BLOCK_SQL_TEMPLATE))
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("clear pool block: {e}")))?;
        Ok(result.rows_affected())
    }

    async fn pool_wait(&self) -> SFResult<PoolWait> {
        let row = sqlx::query(&fill_vocabulary(POOL_WAIT_SQL_TEMPLATE))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("pool wait: {e}")))?;
        // Both columns are read as errors rather than defaulted: a count that
        // failed to decode is not a queue of zero, and `0` here would publish a
        // released queue over a real wait.
        let field_error = |e: sqlx::Error| SFError::Database(format!("pool wait: {e}"));
        Ok(PoolWait {
            rows: row.try_get::<i64, _>("rows").map_err(field_error)?.max(0) as u64,
            oldest_seconds: row
                .try_get::<Option<i64>, _>("oldest_seconds")
                .map_err(field_error)?
                .map(|secs| secs.max(0) as u64),
        })
    }

    async fn get(&self, identity: &ChangeIdentity) -> SFResult<Option<ChangeLedgerRow>> {
        let row = sqlx::query(&format!(
            "SELECT {ROW_COLUMNS} FROM change_ledger l \
             WHERE l.kind = $1 AND l.scope = $2 AND l.literal = $3"
        ))
        .bind(&identity.kind)
        .bind(&identity.scope)
        .bind(&identity.literal)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        match row {
            Some(row) => Self::row_to_entry(&row)
                .map(Some)
                .map_err(SFError::Database),
            None => Ok(None),
        }
    }

    async fn census(&self) -> SFResult<Vec<(ChangeState, u64)>> {
        let rows = sqlx::query("SELECT state, count(*) AS n FROM change_ledger GROUP BY state")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        let mut counted: Vec<(ChangeState, u64)> = Vec::with_capacity(rows.len());
        for row in &rows {
            let state: String = row
                .try_get("state")
                .map_err(|e| SFError::Database(e.to_string()))?;
            let state = state
                .parse::<ChangeState>()
                .map_err(|e| SFError::Database(format!("state column holds {e}")))?;
            let n: i64 = row
                .try_get("n")
                .map_err(|e| SFError::Database(e.to_string()))?;
            counted.push((state, n.max(0) as u64));
        }
        // Every state is answered, zeroes included: a reader comparing two
        // censuses has to see a state that emptied, and a missing key reads the
        // same as a state nobody thought to count.
        Ok(ChangeState::ALL
            .into_iter()
            .map(|state| {
                let n = counted
                    .iter()
                    .find(|(seen, _)| *seen == state)
                    .map(|(_, n)| *n)
                    .unwrap_or(0);
                (state, n)
            })
            .collect())
    }

    async fn funnel(&self, days: u32) -> SFResult<Vec<ChangeFunnelDay>> {
        // One window, two tables, one row per UTC day. The rounds are read from
        // the event stream because a round that failed is recorded nowhere
        // else -- the ledger only ever learns that a change has not landed.
        let since = Utc::now() - chrono::Duration::days(i64::from(days.max(1)));
        // `task_id` is the row's own column and `change_ledger.task_id` is the
        // edge that says which task worked a change. The payload stays TEXT and
        // is deliberately not queried with JSON operators: rows inside the
        // window are fetched whole and their one counted field is parsed here.
        // The historical shape is a serialized Event envelope with the
        // iteration under `payload`; new rows store the iteration body directly.
        let round_rows = sqlx::query(
            "SELECT to_char((e.created_at AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS day, \
                    e.task_id, \
                    e.payload \
               FROM cog_events e \
               JOIN change_ledger l ON l.task_id = e.task_id \
              WHERE e.event_type = $1 \
                AND e.created_at >= $2",
        )
        .bind(cog_core::contract::change_ledger::RALPH_ITERATION_EVENT)
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("funnel rounds: {e}")))?;
        let mut round_totals: std::collections::BTreeMap<
            String,
            (std::collections::HashSet<String>, u64, u64),
        > = std::collections::BTreeMap::new();
        for row in &round_rows {
            let day: String = row
                .try_get("day")
                .map_err(|e| SFError::Database(e.to_string()))?;
            let task_id: String = row
                .try_get("task_id")
                .map_err(|e| SFError::Database(e.to_string()))?;
            let payload: String = row
                .try_get("payload")
                .map_err(|e| SFError::Database(e.to_string()))?;
            let iteration = decode_archived_ralph_iteration(&task_id, &payload)?;
            let entry = round_totals.entry(day).or_default();
            entry.0.insert(task_id);
            entry.1 += 1;
            entry.2 += u64::from(iteration.pge_passed);
        }
        let landings = sqlx::query(
            "SELECT to_char((landed_at AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS day, \
                    count(*) AS landed, \
                    count(*) FILTER (WHERE delivered_rev IS NOT NULL) AS landed_with_rev \
               FROM change_ledger \
              WHERE landed_at >= $1 \
              GROUP BY 1",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("funnel landings: {e}")))?;
        // What the day cost. Read from the gateway's own usage rows rather than
        // counted here: the gateway is the only place that knows a call was made,
        // and the ladder's deliverable ratio is meaningless without it -- six
        // deliveries and one hundred calls is a different problem from six
        // deliveries and forty thousand.
        //
        // A failure to read it does not fail the ladder: the rounds and the
        // landings are still true. It leaves both columns `None`, because a zero
        // there would claim a day of zero spend, which is a measurement, not an
        // absence.
        let usage: Option<Vec<sqlx::postgres::PgRow>> = match sqlx::query(
            // 读事件流，不读汇总表：它是正本，且汇总表的写入已经停了（S39 ②）。
            "SELECT to_char((at AT TIME ZONE 'UTC')::date, 'YYYY-MM-DD') AS day, \
                    count(*) AS calls, \
                    sum(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0))::bigint AS tokens, \
                    count(cost_micros) AS priced_calls, \
                    coalesce(sum(cost_micros), 0)::bigint AS cost_micros, \
                    count(DISTINCT split_part(price_book, '@', 1)) \
                        FILTER (WHERE cost_micros IS NOT NULL) AS currencies, \
                    min(split_part(price_book, '@', 1)) \
                        FILTER (WHERE cost_micros IS NOT NULL) AS currency \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND at >= $1 \
                AND call_result = $2 \
              GROUP BY 1",
        )
        .bind(since)
        .bind(UsageResult::Ok.as_str())
        .fetch_all(&self.pool)
        .await
        {
            Ok(rows) => Some(rows),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "funnel: llm_call events could not be read; the cost columns will say not-measured"
                );
                None
            }
        };

        let mut by_day: std::collections::BTreeMap<String, ChangeFunnelDay> =
            std::collections::BTreeMap::new();
        let count = |row: &sqlx::postgres::PgRow, column: &str| -> SFResult<u64> {
            let n: i64 = row
                .try_get(column)
                .map_err(|e| SFError::Database(e.to_string()))?;
            Ok(n.max(0) as u64)
        };
        for (day, (attempted, rounds, passed)) in round_totals {
            let cell = by_day.entry(day.clone()).or_insert(ChangeFunnelDay {
                day,
                ..Default::default()
            });
            cell.attempted = attempted.len() as u64;
            cell.rounds = rounds;
            cell.passed = passed;
        }
        for row in &landings {
            let day: String = row
                .try_get("day")
                .map_err(|e| SFError::Database(e.to_string()))?;
            let cell = by_day.entry(day.clone()).or_insert(ChangeFunnelDay {
                day,
                ..Default::default()
            });
            cell.landed = count(row, "landed")?;
            cell.landed_with_rev = count(row, "landed_with_rev")?;
        }
        if let Some(usage) = &usage {
            // The read succeeded, so every day it could have covered is measured:
            // a day with no usage row is a measured zero, not an unread column.
            for cell in by_day.values_mut() {
                cell.llm_calls = Some(0);
                cell.tokens = Some(0);
                cell.cost_micros = Some(0);
                cell.unpriced_calls = Some(0);
            }
            for row in usage {
                let day: String = row
                    .try_get("day")
                    .map_err(|e| SFError::Database(e.to_string()))?;
                // Only days the ladder already has a row for: a day with spend
                // but no rounds and no landings is a day this account did not
                // act on, and inventing a row for it would widen the ladder
                // into a spend report.
                let Some(cell) = by_day.get_mut(&day) else {
                    continue;
                };
                let calls = count(row, "calls")?;
                cell.llm_calls = Some(calls);
                cell.tokens = Some(count(row, "tokens")?);
                let priced = count(row, "priced_calls")?;
                // The gap between the two is the day's floor: those calls were
                // served and nothing priced them, so whatever they cost is not
                // in the sum below. It travels next to the sum because no
                // arithmetic over the sum can recover it.
                cell.unpriced_calls = Some(calls.saturating_sub(priced));
                let micros: i64 = row
                    .try_get("cost_micros")
                    .map_err(|e| SFError::Database(e.to_string()))?;
                let currencies: i64 = row
                    .try_get("currencies")
                    .map_err(|e| SFError::Database(e.to_string()))?;
                let currency: Option<String> = row
                    .try_get("currency")
                    .map_err(|e| SFError::Database(e.to_string()))?;
                cell.cost_micros = day_cost(priced, micros, currencies, &currency);
                cell.cost_currency = (currencies == 1).then_some(currency).flatten();
            }
        }
        // BTreeMap keeps the days in order, which is what a time axis needs and
        // what `ORDER BY` in either query alone could not guarantee once the two
        // halves are merged.
        Ok(by_day.into_values().collect())
    }

    async fn demand_closure(&self) -> SFResult<Option<DemandClosure>> {
        // A join rather than a column on the intake. The answer is a property of
        // the pair -- what a document asked for, and what the account currently
        // holds for that identity -- and a column would be a second copy of the
        // account's state, written by whoever last measured and stale for every
        // declaration folded before it. That copy would be wrong in the one
        // direction that matters: a change declared after it was already landed
        // would enter as owed and stay owed without anything ever being wrong
        // enough to notice.
        //
        // The outer join is what keeps a declaration whose change never entered
        // the account counted as owed instead of dropped: it is a demand nobody
        // has measured yet, which is the most owed a demand can be.
        let row = sqlx::query(&fill_vocabulary(DEMAND_CLOSURE_SQL_TEMPLATE))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read demand closure: {e}")))?;
        let satisfied: i64 = row
            .try_get("satisfied")
            .map_err(|e| SFError::Database(e.to_string()))?;
        let owed: i64 = row
            .try_get("owed")
            .map_err(|e| SFError::Database(e.to_string()))?;
        Ok(Some(DemandClosure {
            satisfied: satisfied.max(0) as u64,
            owed: owed.max(0) as u64,
        }))
    }

    async fn blocking_surface(&self) -> SFResult<Option<BlockingSurface>> {
        // Three counts in one statement, because they are one reading: a holder
        // is a row whose delivery is in front of a claim the tree has not
        // confirmed, and what it holds is every other row measured at that same
        // revision. Counting the two in separate reads would let a row land
        // between them and be reported as holding work it had just released.
        //
        // The `DISTINCT` is the difference between "how much is behind this"
        // and "how many pairs": a row measured at a revision two holders both
        // delivered is one row held, not two.
        let row = sqlx::query(&fill_vocabulary(BLOCKING_SURFACE_SQL_TEMPLATE))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read blocking surface: {e}")))?;
        let holders: i64 = row
            .try_get("holders")
            .map_err(|e| SFError::Database(format!("holders: {e}")))?;
        let held: i64 = row
            .try_get("held_landings")
            .map_err(|e| SFError::Database(format!("held_landings: {e}")))?;
        let conflicts: i64 = row
            .try_get("block_conflicts")
            .map_err(|e| SFError::Database(format!("block_conflicts: {e}")))?;
        Ok(Some(BlockingSurface {
            holders: holders.max(0) as u64,
            held_landings: held.max(0) as u64,
            block_conflicts: conflicts.max(0) as u64,
        }))
    }

    async fn blocking_holders(&self) -> SFResult<Option<Vec<BlockingHolder>>> {
        // The same join the surface counts, asked the other way round: one row
        // per holder rather than three totals. It is a second statement on
        // purpose -- the counts have to come from one snapshot to agree, and a
        // per-holder list is not something the totals can be recovered from
        // because a landing two holders stand on is one landing, not two.
        let rows = sqlx::query(&fill_vocabulary(BLOCKING_HOLDERS_SQL_TEMPLATE))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read blocking holders: {e}")))?;
        let mut holders = Vec::with_capacity(rows.len());
        for row in &rows {
            let kind: String = row
                .try_get("kind")
                .map_err(|e| SFError::Database(format!("kind: {e}")))?;
            let scope: String = row
                .try_get("scope")
                .map_err(|e| SFError::Database(format!("scope: {e}")))?;
            let literal: String = row
                .try_get("literal")
                .map_err(|e| SFError::Database(format!("literal: {e}")))?;
            let held: i64 = row
                .try_get("held")
                .map_err(|e| SFError::Database(format!("held: {e}")))?;
            holders.push(BlockingHolder {
                identity: ChangeIdentity::new(kind, scope, literal),
                held: held.max(0) as u64,
            });
        }
        Ok(Some(holders))
    }

    async fn block_census(&self) -> SFResult<Option<Vec<BlockCensus>>> {
        // One row per face the account actually holds, read off the account
        // rather than from a list in the code: a face appears when work is
        // filed under it, and a face declared after this was written needs no
        // change here to be counted. `none` is always printed even at zero --
        // it is the count of work no document filed under a face, and that is
        // a reading in its own right, not the absence of one.
        //
        // The oldest unmeasured age is taken over the owed rows only -- a landed
        // row's measurement stopped being owed work the moment it landed -- and
        // is `NULL` when every owed row in the face has been measured, which is
        // a different answer from zero seconds.
        //
        // The undecided count is taken from the same rows as the owed bucket,
        // because a row is in that bucket whether it is waiting its turn or
        // whether nothing has ever looked at it. It is reported beside the
        // bucket rather than split out of it: the three buckets are what adds up
        // to the face's population, and a fourth would make that sum double
        // count these rows.
        //
        // Beside it, the age of the newest movement anywhere in the face, from
        // the same rows and the same pass. The two answer different questions: a
        // face can owe work it has not measured for a week while having been
        // filed into an hour ago, and a face that holds nothing live is only
        // finished rather than between jobs if nothing in it has moved for a
        // while. Measured here rather than counted by the pass, because a
        // counter would be forgotten by a restart and would count ticks rather
        // than time.
        let rows = sqlx::query(&fill_vocabulary(BLOCK_CENSUS_SQL_TEMPLATE))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read block census: {e}")))?;
        // Per (face, bucket) row: the count, the oldest unmeasured age among
        // the owed rows, and the age of the newest movement in the bucket. The
        // face's own newest movement is the smallest of those ages, since the
        // age counts backwards from now.
        let mut counted: Vec<(String, String, i64, Option<f64>, Option<f64>)> =
            Vec::with_capacity(rows.len());
        for row in &rows {
            counted.push((
                row.try_get("block")
                    .map_err(|e| SFError::Database(format!("block: {e}")))?,
                row.try_get("state")
                    .map_err(|e| SFError::Database(format!("state: {e}")))?,
                row.try_get("n")
                    .map_err(|e| SFError::Database(format!("n: {e}")))?,
                row.try_get("oldest_unmeasured_secs")
                    .map_err(|e| SFError::Database(format!("oldest_unmeasured_secs: {e}")))?,
                row.try_get("newest_activity_secs")
                    .map_err(|e| SFError::Database(format!("newest_activity_secs: {e}")))?,
            ));
        }
        let mut names: Vec<&str> = counted
            .iter()
            .map(|(block, _, _, _, _)| block.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        if !names.contains(&ChangeBlock::NONE.as_str()) {
            names.insert(0, ChangeBlock::NONE.as_str());
        }
        // 这三处比的是查询返回的桶名，而桶名就是 `as_str` 写进去的那个词：比作
        // 字面量的话，改一位枚举的名字，写进去的词变了、这里没变，每一行都会被
        // 读成「还没落地」。
        // 这三个桶名由查询的 CASE 写死，不是状态词：`retired` 与 `undecided` 现在是
        // `pending` 行上的两条理由（`retire_reason` / `unsettled_reason`），普查把它们
        // 单独数出来是因为「判过不该持有」与「这一趟没读到」在待办面上都不该和
        // 「排着队」混成一片。状态本身只有 `landed` 从枚举来。
        let landed_word = ChangeState::Landed.as_str();
        let retired_word = "retired";
        let undecided_word = "undecided";
        let mut census = Vec::with_capacity(names.len());
        for name in names {
            let landed = counted
                .iter()
                .filter(|(found, state, _, _, _)| found == name && state == landed_word)
                .map(|(_, _, n, _, _)| *n)
                .sum::<i64>();
            let owed = counted
                .iter()
                .filter(|(found, state, _, _, _)| {
                    found == name && state != landed_word && state != retired_word
                })
                .map(|(_, _, n, _, _)| *n)
                .sum::<i64>();
            let retired = counted
                .iter()
                .filter(|(found, state, _, _, _)| found == name && state == retired_word)
                .map(|(_, _, n, _, _)| *n)
                .sum::<i64>();
            // Counted out of the same rows as `owed` rather than beside it: a
            // row is undone either because it is queued or because nobody has
            // looked, and those two are the same entry in the owed bucket. The
            // face keeps both numbers so a reader can tell a queue from work
            // that was filed and then never asked about.
            let undecided = counted
                .iter()
                .filter(|(found, state, _, _, _)| found == name && state == undecided_word)
                .map(|(_, _, n, _, _)| *n)
                .sum::<i64>();
            let oldest = counted
                .iter()
                .filter(|(found, state, _, _, _)| {
                    found == name && state != landed_word && state != retired_word
                })
                .filter_map(|(_, _, _, secs, _)| *secs)
                .fold(None::<f64>, |acc, secs| {
                    Some(acc.map_or(secs, |a| a.max(secs)))
                });
            let newest = counted
                .iter()
                .filter(|(found, _, _, _, _)| found == name)
                .filter_map(|(_, _, _, _, secs)| *secs)
                .fold(None::<f64>, |acc, secs| {
                    Some(acc.map_or(secs, |a| a.min(secs)))
                });
            let block = ChangeBlock::named(name).map_err(|e| SFError::Database(e.clone()))?;
            census.push(BlockCensus {
                block,
                landed: landed.max(0) as u64,
                owed: owed.max(0) as u64,
                retired: retired.max(0) as u64,
                undecided: undecided.max(0) as u64,
                oldest_unmeasured_secs: oldest.map(|secs| secs.max(0.0) as u64),
                newest_activity_secs: newest.map(|secs| secs.max(0.0) as u64),
            });
        }
        Ok(Some(census))
    }

    async fn record_dispatch_state(&self, state: &DispatchState) -> SFResult<()> {
        sqlx::query(RECORD_DISPATCH_STATE_SQL)
            .bind(state.decision.as_str())
            .bind(state.pool.as_str())
            .bind(state.pending as i64)
            .bind(state.submitted as i64)
            .bind(state.already as i64)
            .bind(state.failed as i64)
            .bind(state.dead_environment as i64)
            .bind(state.held_back as i64)
            .bind(state.rearmed as i64)
            .bind(state.unmeasurable as i64)
            .bind(state.resume_at_unix)
            .bind(state.evidenced_recovery_unix)
            .bind(state.quota_window_secs as i64)
            .bind(state.sources_unread.as_deref())
            // The three travel as one `Option` on the contract: a pass that read
            // no pace writes three NULLs, and a pass that read one writes all
            // three, so a reader never sees a window figure without the two it
            // is read against.
            .bind(state.window_pace.map(|pace| pace.allowance_tokens as i64))
            .bind(state.window_pace.map(|pace| pace.spent_tokens as i64))
            .bind(state.window_pace.map(|pace| pace.reserve_tokens as i64))
            // The ramp's anchor, so the batch can be read against how long the
            // allowance had been accruing when it was sized. A pace that states
            // no window start keeps it NULL rather than writing epoch zero,
            // which would read as a window that began in 1970.
            .bind(
                state
                    .window_pace
                    .map(|pace| pace.window_start_unix)
                    .filter(|start| *start > 0),
            )
            // `None` is not zero: a pass whose commit log could not be read
            // says nothing about delivery, and writing zero would make that
            // failure read as "nothing was delivered".
            .bind(state.delivered.map(|count| count as i64))
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("record dispatch state: {e}")))?;
        Ok(())
    }

    async fn write_windows(&self) -> SFResult<Option<Vec<WriteWindow>>> {
        // Every row, whatever state it is in: the caller reduces them to a
        // reading with one rule, and a query that applied that rule here would
        // be a second copy of it -- and would make the revoked row, the
        // inconsistent one and the self-approved one unreadable, which are
        // precisely the rows the reading exists to surface.
        //
        // The table's absence is not caught and answered with an empty set: a
        // deployment that has not run the migration has no windows *and* no
        // way to say so, and turning a failed read into "nothing is approved"
        // would trade a missing reading for a false one. The caller publishes
        // no cell in that case, which is the reading for "not measured".
        let rows = sqlx::query(WRITE_WINDOW_COLUMNS_SQL)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read write windows: {e}")))?;
        let mut windows = Vec::with_capacity(rows.len());
        for row in &rows {
            let field_error =
                |e: sqlx::Error| SFError::Database(format!("read write windows: {e}"));
            windows.push(WriteWindow {
                window_id: row.try_get("window_id").map_err(field_error)?,
                path_scope: row.try_get("path_scope").map_err(field_error)?,
                writer: row.try_get("writer").map_err(field_error)?,
                approver: row.try_get("approver").map_err(field_error)?,
                requested_at: row.try_get("requested_at").map_err(field_error)?,
                approved_at: row.try_get("approved_at").map_err(field_error)?,
                expires_at: row.try_get("expires_at").map_err(field_error)?,
                revoked_at: row.try_get("revoked_at").map_err(field_error)?,
            });
        }
        Ok(Some(windows))
    }

    async fn landed_tally_since(
        &self,
        since: DateTime<Utc>,
        prefix: &str,
    ) -> SFResult<LandedTally> {
        // 两条都在同一批行上数：分母是这段时间里落到 `landed` 的全部行，
        // 分子是其中字面量以 `prefix` 开头的那些。用 `starts_with` 而不是
        // `LIKE prefix || '%'`，因为前缀来自调用方、里面可能有 LIKE 的通配符
        // ——那会让「以 principle: 开头」变成「以 principl 开头再加一个字符」，
        // 分母不变而分子悄悄变大，而这两条读数正是除法的上下两个数。
        //
        // 按 `landed_at` 取窗口，不按 `measured_at`：问题问的是「这段时间落下
        // 了什么」，而重检会把 `measured_at` 推到现在——按它取窗口等于让一条
        // 天天被重检的老落地每拍都算新落地。
        let row = sqlx::query(
            "SELECT count(*) FILTER (WHERE starts_with(literal, $2)) AS matching, \
                    count(*) AS total \
               FROM change_ledger \
              WHERE landed_at >= $1",
        )
        .bind(since)
        .bind(prefix)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read landed tally: {e}")))?;
        let field_error = |e: sqlx::Error| SFError::Database(format!("read landed tally: {e}"));
        let matching: i64 = row.try_get("matching").map_err(field_error)?;
        let total: i64 = row.try_get("total").map_err(field_error)?;
        Ok(LandedTally {
            matching: matching.max(0) as u64,
            total: total.max(0) as u64,
        })
    }
}

/// What one day's priced calls add up to, or `None` when the column cannot say.
///
/// Two ways a sum of prices is not a price: it covers no call at all (the day has
/// traffic but nothing priced it, or no traffic), or it adds up more than one
/// currency. Both are answered with `None` rather than with the number, because
/// the number would be printed as the day's cost and read as one. A day priced in
/// one currency is the sum, including a sum of zero -- a measured day of no spend
/// is a measurement.
///
/// The uncovered calls are not part of this decision: they travel in
/// `unpriced_calls`, which is what lets the reader print the sum as the floor it
/// is instead of hiding it.
fn day_cost(priced: u64, micros: i64, currencies: i64, currency: &Option<String>) -> Option<i64> {
    if priced == 0 || currencies != 1 || currency.is_none() {
        return None;
    }
    Some(micros)
}

/// Decode one archived `ralph_iteration` payload into its contract struct.
///
/// New rows store [`RalphIteration`] directly: `task_id`, `event_type`, the
/// position and the timestamp are columns, not payload fields. Historical rows
/// stored the serialized [`cog_core::Event`] envelope around the same body.
/// Both decode into the one fixed struct; an envelope only counts as the old
/// wrapper when its task and type agree with the row's own columns.
fn decode_archived_ralph_iteration(task_id: &str, payload: &str) -> SFResult<RalphIteration> {
    if let Ok(envelope) = serde_json::from_str::<cog_core::Event>(payload) {
        if envelope.task_id == task_id
            && envelope.event_type == cog_core::contract::change_ledger::RALPH_ITERATION_EVENT
        {
            return serde_json::from_value::<RalphIteration>(envelope.payload)
                .map_err(|e| SFError::Database(format!("funnel round payload: {e}")));
        }
    }
    serde_json::from_str::<RalphIteration>(payload)
        .map_err(|e| SFError::Database(format!("funnel round payload: {e}")))
}

#[allow(clippy::items_after_test_module)] // runtime account readers follow this fixture module
#[cfg(test)]
mod templates {
    use super::*;

    /// Every template a statement is built from, so a new one is added here
    /// rather than skipped.
    const TEMPLATES: &[(&str, &str)] = &[
        ("RECORD_READING", RECORD_READING_SQL_TEMPLATE),
        ("APPLY_MEASUREMENT", APPLY_MEASUREMENT_SQL_TEMPLATE),
        ("DEMAND_CLOSURE", DEMAND_CLOSURE_SQL_TEMPLATE),
        ("BLOCKING_SURFACE", BLOCKING_SURFACE_SQL_TEMPLATE),
        ("BLOCKING_HOLDERS", BLOCKING_HOLDERS_SQL_TEMPLATE),
        ("BLOCK_CENSUS", BLOCK_CENSUS_SQL_TEMPLATE),
        ("STAMP_POOL_BLOCK", STAMP_POOL_BLOCK_SQL_TEMPLATE),
        ("CLEAR_POOL_BLOCK", CLEAR_POOL_BLOCK_SQL_TEMPLATE),
        ("POOL_WAIT", POOL_WAIT_SQL_TEMPLATE),
    ];

    /// Every statement the account reads or writes a retirement with, so one
    /// added later falls inside the gate below rather than beside it.
    const RETIREMENT_STATEMENTS: &[(&str, &str)] = &[
        ("FOLD_RETIRE_SELECT", FOLD_RETIRE_SELECT_SQL),
        ("FOLD_RETIRE_MARK", FOLD_RETIRE_MARK_SQL),
        ("PENDING_RETIRE", PENDING_RETIRE_SQL),
    ];

    /// A day priced in one currency is its sum, zero included. A day with no
    /// priced call, or with prices from two price books in different currencies,
    /// is `None` -- both directions, because a function that only ever returned
    /// `None` would pass the second half and silently delete the column.
    #[test]
    fn a_day_has_a_cost_only_when_one_currency_prices_at_least_one_call() {
        let cny = Some("CNY".to_string());
        assert_eq!(day_cost(3, 2_700, 1, &cny), Some(2_700));
        assert_eq!(
            day_cost(0, 0, 0, &None),
            None,
            "no priced call is no money to state, not zero spent"
        );
        assert_eq!(
            day_cost(0, 0, 1, &cny),
            None,
            "a priced-count of zero with a currency is a row that cannot be trusted"
        );
        // A day of calls that all priced at zero is a measurement of zero.
        assert_eq!(
            day_cost(2, 0, 1, &cny),
            Some(0),
            "a measured day of no spend is a measurement, not an absence"
        );
        assert_eq!(
            day_cost(4, 9_000, 2, &Some("CNY".to_string())),
            None,
            "a sum over two currencies is not a sum"
        );
        assert_eq!(
            day_cost(4, 9_000, 1, &None),
            None,
            "a priced day with no currency named cannot be printed at all"
        );
    }

    #[test]
    fn the_funnel_decodes_ralph_iterations_from_legacy_and_bare_payloads() {
        let iteration = |number: u32, pge_passed: bool| RalphIteration {
            iteration: number,
            reset_strategy: cog_core::contract::change_ledger::ResetStrategy::Modified,
            pge_passed,
            feedback: String::new(),
            snapshot: serde_json::json!({}),
            progress: None,
            run_id: None,
            finished_at: None,
        };
        let bare = serde_json::to_string(&iteration(1, true)).unwrap();
        assert!(
            decode_archived_ralph_iteration("change-ledger-1", &bare)
                .unwrap()
                .pge_passed
        );
        let failed = serde_json::to_string(&iteration(2, false)).unwrap();
        assert!(
            !decode_archived_ralph_iteration("change-ledger-1", &failed)
                .unwrap()
                .pge_passed,
            "false is counted as a round, not a passed round"
        );

        let legacy = cog_core::Event {
            offset: 0,
            task_id: "change-ledger-1".to_string(),
            event_type: cog_core::contract::change_ledger::RALPH_ITERATION_EVENT.to_string(),
            payload: serde_json::to_value(iteration(1, true)).unwrap(),
            timestamp: Utc::now(),
        };
        assert!(
            decode_archived_ralph_iteration(
                "change-ledger-1",
                &serde_json::to_string(&legacy).unwrap()
            )
            .unwrap()
            .pge_passed
        );

        let mismatched = cog_core::Event {
            task_id: "another-task".to_string(),
            ..legacy
        };
        assert!(
            decode_archived_ralph_iteration(
                "change-ledger-1",
                &serde_json::to_string(&mismatched).unwrap()
            )
            .is_err(),
            "an envelope disagreeing with the row's task column is not unwrapped"
        );
    }

    /// A slot nobody fills is not a missing word, it is a statement the database
    /// refuses to parse -- at the moment the ledger is written, not before.
    #[test]
    fn every_template_renders_without_a_slot_left_behind() {
        for (name, template) in TEMPLATES {
            let sql = fill_vocabulary(template);
            assert!(
                !sql.contains('{'),
                "{name} 还有没填的槽，这条语句发到数据库会被拒：{sql}"
            );
        }
    }

    /// The reader counts three buckets, and the statement has to name each one
    /// by the word the reader looks up -- otherwise the bucket reads as zero and
    /// nobody can tell that apart from a face with nothing in it.
    ///
    /// The two reason buckets are decided by the reason columns now, not by a
    /// state word: `retired` and `undecided` stopped being states, so a statement
    /// that still branched on `state = 'undecided'` would match nothing at all
    /// and answer exactly like a face with no unsettled rows.
    #[test]
    fn the_census_emits_every_bucket_the_reader_counts_by_name() {
        let sql = fill_vocabulary(BLOCK_CENSUS_SQL_TEMPLATE);
        let landed = ChangeState::Landed.as_str();
        assert!(
            sql.contains(&format!("WHEN state = '{landed}' THEN '{landed}'")),
            "the landed bucket is read by name but the statement never emits it: {sql}"
        );
        for (reason, bucket) in [
            ("retire_reason IS NOT NULL", "retired"),
            ("unsettled_reason IS NOT NULL", "undecided"),
        ] {
            assert!(
                sql.contains(&format!("{reason} THEN '{bucket}'")),
                "the `{bucket}` bucket is read by name but nothing in the statement emits it: \
                 {sql}"
            );
        }
        assert!(
            sql.contains("ELSE 'owed'"),
            "the remaining pending rows have to land somewhere the reader calls owed: {sql}"
        );
    }

    /// The statement branches on the two states the vocabulary holds and on
    /// nothing else.
    ///
    /// A state word copied into SQL does not fail when the enum changes -- it
    /// matches no row and reads as an empty bucket. This pins the statement to
    /// the vocabulary: the landed arm must name the word the enum writes, and no
    /// arm may test a state this crate no longer has.
    #[test]
    fn the_census_branches_on_the_states_the_vocabulary_holds() {
        let sql = fill_vocabulary(BLOCK_CENSUS_SQL_TEMPLATE);
        assert!(
            !sql.contains("{state:"),
            "a vocabulary slot was left unfilled, which reads as a literal `{{` in the query: \
             {sql}"
        );
        for state in ChangeState::ALL {
            let word = state.as_str();
            let tested = format!("state = '{word}'");
            if state == ChangeState::Landed {
                assert!(sql.contains(&tested), "the landed arm is missing: {sql}");
            } else {
                assert!(
                    !sql.contains(&tested),
                    "`{word}` has no bucket of its own: its rows belong in `owed`, and an arm \
                     for it would count them twice: {sql}"
                );
            }
        }
        for old in ["conflict", "partial", "undecided", "retired"] {
            assert!(
                !sql.contains(&format!("state = '{old}'")),
                "the statement still tests `{old}`, a state the account no longer has: {sql}"
            );
        }
    }

    /// The block statements name the pool wait and nothing else: the stamp must
    /// not relabel a block somebody else set, and the clear must not release it.
    #[test]
    fn the_pool_block_statements_name_the_pool_reason() {
        let pool = BlockedReason::PoolUnavailable.as_str();
        let stamp = fill_vocabulary(STAMP_POOL_BLOCK_SQL_TEMPLATE);
        let clear = fill_vocabulary(CLEAR_POOL_BLOCK_SQL_TEMPLATE);
        assert!(
            stamp.contains(&format!("SET blocked_reason = '{pool}'")),
            "{stamp}"
        );
        assert!(
            stamp.contains(&format!("blocked_reason = '{pool}'")),
            "the stamp stopped leaving other people's blocks alone: {stamp}"
        );
        assert!(
            clear.contains(&format!("blocked_reason = '{pool}'")),
            "the clear stopped selecting on the reason: {clear}"
        );
        assert!(clear.contains("blocked_reason = NULL"));
    }

    /// A retirement's reason is written once, by the side that decided it, and
    /// the account can only ever read the one already there.
    ///
    /// `change_ledger_retired` is keyed by the identity alone and its writer
    /// inserts `DO NOTHING`, so a second classification of a row is the same
    /// retirement and cannot hang a second reason beside the first. What that
    /// makes the reason column is not a one-off argument passed at fold time: it
    /// is the only copy of the judgement that exists, and it cannot be revised
    /// afterwards. Hence the order the fold owes it -- read the row, take the
    /// reason off it, and stamp the row as folded -- because a fold that wrote a
    /// reason of its own would be a second decision about a row it merely
    /// carries out, and the first one would be unrecoverable.
    ///
    /// The premise is read from the schema rather than taken from this comment:
    /// one row per identity is what makes the reason single, and a non-null
    /// reason is what makes it a statement rather than a blank. The statement
    /// side is read rendered, and every word comes from `RetireReason::ALL`, so
    /// a reason added to the vocabulary moves this with it instead of leaving a
    /// check on a spelling the tree no longer writes.
    ///
    /// principle: feedback_a_retirement_reason_cannot_be_rewritten_so_read_the_row_first
    #[test]
    fn the_retirement_reason_is_read_off_the_row_and_never_written_back() {
        // The premise, squashed so it is the columns that are compared rather
        // than the migration's alignment.
        let intake =
            include_str!("../../migrations/postgres/041_change_ledger_retired_intake.up.sql");
        let intake = intake.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            intake.contains("PRIMARY KEY (kind, scope, literal)"),
            "the intake stopped keying a row by its identity alone, so two classifiers can now \
             hang two reasons on one row and the fold has to pick one of them: {intake}"
        );
        assert!(
            intake.contains("reason VARCHAR(32) NOT NULL"),
            "the intake accepts a retirement with no reason, which is a judgement that can be \
             blanked after it is written: {intake}"
        );

        let fold = FOLD_RETIRE_SELECT_SQL;
        assert!(
            fold.contains("literal, reason"),
            "the fold takes the row without the reason it carries, so applying it means deciding \
             a verdict the classified row already holds: {fold}"
        );
        assert!(
            fold.contains("WHERE folded_at IS NULL"),
            "the fold stopped selecting what is still unfolded: {fold}"
        );

        let mark = FOLD_RETIRE_MARK_SQL;
        assert!(
            mark.starts_with("UPDATE change_ledger_retired SET folded_at = now()"),
            "the fold's write stopped being a stamp on the row it read: {mark}"
        );
        assert!(
            mark.contains("WHERE folded_at IS NULL"),
            "the stamp lost the guard that keeps a re-run from moving a time an earlier fold \
             set: {mark}"
        );

        for (name, statement) in RETIREMENT_STATEMENTS {
            assert!(
                !statement.contains("reason ="),
                "{name} assigns the retirement's reason: the judgement is written once by the \
                 side that decided it, and a statement that writes it here is a second decision \
                 about a row this side only folds: {statement}"
            );
        }

        // The applied measurement carries the reason it was handed and no word of
        // its own: a reason spelled in this statement would file a row under a
        // verdict nothing classified it as.
        let applied = fill_vocabulary(APPLY_MEASUREMENT_SQL_TEMPLATE);
        assert!(
            applied.contains("retire_reason = EXCLUDED.retire_reason"),
            "the account stopped carrying the folded measurement's reason onto the row: {applied}"
        );
        for reason in RetireReason::ALL {
            let word = reason.as_str();
            assert!(
                !applied.contains(word),
                "the statement that folds a retirement spells the reason `{word}` itself, so a \
                 row nothing classified that way reads as if something had: {applied}"
            );
        }
    }

    /// The wait reading counts the rows the stamp marked, and only those.
    ///
    /// The stamp is deliberately narrow -- a block somebody set for a reason of
    /// their own is not this pass's to relabel -- so the reading that says how
    /// long the queue has been stuck has to be narrow the same way. A count that
    /// took every blocked row would report a row waiting on an owner as waiting
    /// on the pool, and the age that comes with it would be that row's: the
    /// figure a person acts on would be wrong in the one direction that sends
    /// them looking at a pool that is fine.
    ///
    /// The state half is the same argument from the other side: a block left on
    /// a row that has since landed is the clear's business, and counting it here
    /// would report work waiting that nobody is owed.
    #[test]
    fn the_pool_wait_counts_only_the_rows_the_stamp_marked() {
        let pool = BlockedReason::PoolUnavailable.as_str();
        let pending = ChangeState::Pending.as_str();
        let wait = fill_vocabulary(POOL_WAIT_SQL_TEMPLATE);
        assert!(
            wait.contains(&format!("blocked_reason = '{pool}'")),
            "the wait reading stopped selecting on the reason the stamp writes, so a row blocked \
             for a reason of its own is counted as waiting on the pool: {wait}"
        );
        assert!(
            wait.contains(&format!("state = '{pending}'")),
            "the wait reading stopped holding itself to the queued rows, so a block left on a row \
             that has moved on reads as work still waiting: {wait}"
        );
    }
}

/// 一行变更账从事实折出来的样子：重建写回的是它，逐行比对读的也是它。
///
/// 一次折叠只有一份实现：重建若自己再折一遍，「表与流相等」这件事会有两个口径，
/// 而两个口径相等的唯一时间点是它们刚好都没改过。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldedChangeAccount {
    pub state: String,
    pub measured_at: Option<chrono::DateTime<chrono::Utc>>,
    pub measured_rev: Option<String>,
    pub retire_reason: Option<String>,
    pub unsettled_reason: Option<String>,
    pub parent_observation: Option<String>,
    pub delivered_rev: Option<String>,
    pub title: Option<String>,
    pub assertion: Option<String>,
    pub first_seen_rev: Option<String>,
    /// 引用：doc → 那份文档说的是什么。
    pub sources: std::collections::BTreeMap<String, FoldedCitation>,
    /// 折到流上的哪个位置：这一行读到的最深一条事实的 `seq`。0 是「还没有人折过它」。
    pub as_of_seq: i64,
}

/// 一条引用：哪份文档、它当时的判决、要求的档与面。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldedCitation {
    pub verdict: Option<String>,
    pub priority: String,
    pub block: String,
}

/// 从流折出整本变更账：判定（最后一条）、交付（最后一条）、声明（title／assertion
/// 与每条引用各取最后一次说法）。
pub async fn fold_change_account(
    pool: &sqlx::PgPool,
) -> SFResult<std::collections::BTreeMap<String, FoldedChangeAccount>> {
    fold_change_account_from(
        pool,
        &std::collections::BTreeMap::new(),
        &std::collections::BTreeMap::new(),
    )
    .await
}

/// 同 [`fold_change_account`]，但从一张已有的账与每一行的水位出发：只折水位之后的
/// 事实，水位之前的那些格子由 `seed` 带进来。
///
/// 增量与全量共用这一份折叠：两份折法「相等」的时机只有它们刚好都没改过。
/// 一行判决事实：身份三格、位置、序号与载荷原文。
type JudgedFactRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    chrono::DateTime<chrono::Utc>,
    i64,
    String,
);

/// 一行投递事实：身份三格、序号与载荷原文。
type DeliveredFactRow = (Option<String>, Option<String>, Option<String>, i64, String);

pub async fn fold_change_account_from(
    pool: &sqlx::PgPool,
    since: &std::collections::BTreeMap<String, i64>,
    seed: &std::collections::BTreeMap<String, FoldedChangeAccount>,
) -> SFResult<std::collections::BTreeMap<String, FoldedChangeAccount>> {
    use std::collections::BTreeMap;
    let mut account: BTreeMap<String, FoldedChangeAccount> = seed.clone();
    let newer = |identity: &String, seq: i64| -> bool {
        since
            .get(identity)
            .map(|floor| seq > *floor)
            .unwrap_or(true)
    };

    let judgements: Vec<JudgedFactRow> = sqlx::query_as(
        "SELECT change_kind_text, change_scope_text, change_literal_text, at, seq, \
                    attributes FROM cogneva_event \
              WHERE kind = 'change_judged' ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| SFError::Database(format!("read change judgements: {e}")))?;
    for (kind, scope, literal, at, seq, attributes) in judgements {
        // 身份缺一格就说不出这是哪条变更。空串拼出来的身份与账上任何一行都对不上，
        // 折进来只会造幽灵行，还会在重折时把它写进表——所以读不懂的事实不折，由
        // `change_ledger_unreadable_facts` 点数。
        let (Some(kind), Some(scope)) = (kind, scope) else {
            continue;
        };
        let identity = format!("{kind}|{scope}|{}", literal.unwrap_or_default());
        if !newer(&identity, seq) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&attributes) else {
            continue;
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(|found| found.as_str())
                .map(str::to_string)
        };
        let Some(state) = text("state") else { continue };
        let entry = account.entry(identity).or_default();
        entry.state = state;
        entry.measured_at = Some(at);
        entry.as_of_seq = entry.as_of_seq.max(seq);
        entry.measured_rev = text("measured_rev");
        entry.retire_reason = text("retire_reason");
        entry.unsettled_reason = text("unsettled_reason");
        entry.parent_observation = text("parent_observation");
    }

    // 投递是另一类事实（`change_delivered`）：载荷只带 `rev`。它不移动状态，但
    // `delivered_rev` 这一格与判决格一样只从流折回来——不读这一类，账上的投递读数
    // 会被下一次重折抹掉（实测 2026-12-09：89 格）。
    let deliveries: Vec<DeliveredFactRow> = sqlx::query_as(
        "SELECT change_kind_text, change_scope_text, change_literal_text, seq, attributes \
               FROM cogneva_event WHERE kind = 'change_delivered' ORDER BY seq",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| SFError::Database(format!("read change deliveries: {e}")))?;
    for (kind, scope, literal, seq, attributes) in deliveries {
        let (Some(kind), Some(scope)) = (kind, scope) else {
            continue;
        };
        let identity = format!("{kind}|{scope}|{}", literal.unwrap_or_default());
        if !newer(&identity, seq) {
            continue;
        }
        let rev = serde_json::from_str::<serde_json::Value>(&attributes)
            .ok()
            .and_then(|value| {
                value
                    .get("rev")
                    .and_then(|rev| rev.as_str())
                    .map(str::to_string)
            });
        let entry = account.entry(identity).or_default();
        entry.delivered_rev = rev;
        entry.as_of_seq = entry.as_of_seq.max(seq);
    }

    Ok(account)
}

/// 流上有多少条 `change_judged` 说不出自己是哪条变更（身份第一格或第二格缺）。
///
/// 这个数就是「折叠跳过了几条」：跳过是对的（空串身份会造幽灵行），但跳过了多少
/// 必须是一条读得出来的读数——2026-12-09 之前它读不出来，78,831 条旧拼写的事件
/// 静默折成了 5,933 条幽灵身份。
pub async fn change_ledger_unreadable_facts(pool: &sqlx::PgPool) -> SFResult<u64> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cogneva_event \
          WHERE kind = 'change_judged' \
            AND (change_kind_text IS NULL OR change_scope_text IS NULL)",
    )
    .fetch_one(pool)
    .await
    .map_err(|e| SFError::Database(format!("count unreadable judgements: {e}")))?;
    Ok(count.max(0) as u64)
}

/// 还有多少条事实用旧拼写写身份第二格（`scope` 而不是 `change_scope`）。
///
/// 这是生成列里那条兼容臂的到期信号：旧拼写所在的月份整月归档、DETACH 之后它归零，
/// 那时删掉兼容臂。读到 0 与读不到（查询失败）在命令输出里分得开：前者是一行 0，
/// 后者不为这一行打印任何东西。
pub async fn change_ledger_legacy_scope_facts(pool: &sqlx::PgPool) -> SFResult<u64> {
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE legacy_scope_used")
            .fetch_one(pool)
            .await
            .map_err(|e| SFError::Database(format!("count legacy-spelled judgements: {e}")))?;
    Ok(count.max(0) as u64)
}

/// 从流重建变更账里**发生过的**那部分：每个身份取最后一条 `change_judged`／
/// `change_delivered`，写回账本行与它的引用。
///
/// 声明（title／assertion／doc 等）不进流：正本是 git 规格，由 reading 摄入直接
/// 写行；重建之后要恢复它们，重跑摄入，而不是从事件里造一份。
pub(crate) async fn rebuild_from_events(pool: &sqlx::PgPool) -> SFResult<u64> {
    let account = fold_change_account(pool).await?;
    if account.is_empty() {
        return Ok(0);
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| SFError::Database(format!("begin change rebuild: {e}")))?;
    for (identity, row) in &account {
        write_account(&mut tx, identity, row).await?;
    }
    tx.commit()
        .await
        .map_err(|e| SFError::Database(format!("commit change rebuild: {e}")))?;
    Ok(account.len() as u64)
}

/// 把折出来的一行写回账本（行＋它的引用＋两列排序值）。重折与增量重折共用这一份，
/// 两份写法分家时，「表是流的一份投影」会有两个口径。
async fn write_account(
    tx: &mut sqlx::PgConnection,
    identity: &str,
    row: &FoldedChangeAccount,
) -> SFResult<()> {
    let parts: Vec<&str> = identity.split('|').collect();
    if parts.len() != 3 {
        return Ok(());
    }
    // 行本身：状态与测量那几格来自判定，title／assertion／first_seen 来自声明。
    // 同一句 upsert 里写齐，是因为它们描述的是同一行；分开写会让重建中途停下时
    // 留下「状态是新的、title 是旧的」这种读起来像真的一行。
    let task_id = (parts[0] == "task" && parts[2].is_empty()).then_some(parts[1]);
    sqlx::query(
        "INSERT INTO change_ledger \
            (kind, scope, literal, task_id, state, first_seen_at, measured_at, measured_rev, \
             retire_reason, unsettled_reason, parent_observation, delivered_rev, \
             title, assertion, first_seen_rev, as_of_seq) \
         VALUES ($1, $2, $3, $15, $4, COALESCE($5, now()), $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
         ON CONFLICT (kind, scope, literal) DO UPDATE SET \
             task_id = COALESCE(EXCLUDED.task_id, change_ledger.task_id), \
             state = EXCLUDED.state, \
             measured_at = EXCLUDED.measured_at, \
             measured_rev = EXCLUDED.measured_rev, \
             retire_reason = EXCLUDED.retire_reason, \
             unsettled_reason = EXCLUDED.unsettled_reason, \
             parent_observation = EXCLUDED.parent_observation, \
             delivered_rev = COALESCE(EXCLUDED.delivered_rev, change_ledger.delivered_rev), \
             title = COALESCE(EXCLUDED.title, change_ledger.title), \
             assertion = COALESCE(EXCLUDED.assertion, change_ledger.assertion), \
             first_seen_rev = COALESCE(change_ledger.first_seen_rev, EXCLUDED.first_seen_rev), \
             as_of_seq = GREATEST(change_ledger.as_of_seq, EXCLUDED.as_of_seq)",
    )
    .bind(parts[0])
    .bind(parts[1])
    .bind(parts[2])
    .bind(&row.state)
    .bind(row.measured_at)
    .bind(&row.measured_rev)
    .bind(&row.retire_reason)
    .bind(&row.unsettled_reason)
    .bind(&row.parent_observation)
    .bind(&row.delivered_rev)
    .bind(&row.title)
    .bind(&row.assertion)
    .bind(&row.first_seen_rev)
    .bind(row.as_of_seq)
    .bind(task_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| SFError::Database(format!("rebuild {identity}: {e}")))?;
    for (doc, citation) in &row.sources {
        sqlx::query(
            "INSERT INTO change_ledger_sources (kind, scope, literal, doc, verdict, priority, block) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (kind, scope, literal, doc) DO UPDATE SET \
                 verdict = EXCLUDED.verdict, priority = EXCLUDED.priority, block = EXCLUDED.block",
        )
        .bind(parts[0])
        .bind(parts[1])
        .bind(parts[2])
        .bind(doc)
        .bind(&citation.verdict)
        .bind(&citation.priority)
        .bind(&citation.block)
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(format!("rebuild citation {identity}/{doc}: {e}")))?;
    }
    sqlx::query(RECOUNT_SQL)
        .bind(parts[0])
        .bind(parts[1])
        .bind(parts[2])
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(format!("recount rebuilt {identity}: {e}")))?;

    Ok(())
}

/// 库里的账读成折叠用的同一形状：行 + 它的每一条引用。
pub async fn read_table_account(
    pool: &sqlx::PgPool,
) -> SFResult<std::collections::BTreeMap<String, FoldedChangeAccount>> {
    use std::collections::BTreeMap;
    // 行的形状：身份三格、八格可空读数与水位。
    type AccountRow = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    );
    let rows: Vec<AccountRow> = sqlx::query_as(
        "SELECT kind || '|' || scope || '|' || literal, state, title, assertion, \
            first_seen_rev, measured_rev, retire_reason, unsettled_reason, \
            parent_observation, delivered_rev, as_of_seq \
       FROM change_ledger",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| SFError::Database(format!("read the change ledger: {e}")))?;
    let mut table: BTreeMap<String, FoldedChangeAccount> = BTreeMap::new();
    for row in rows {
        table.insert(
            row.0,
            FoldedChangeAccount {
                state: row.1,
                title: row.2,
                assertion: row.3,
                first_seen_rev: row.4,
                measured_rev: row.5,
                retire_reason: row.6,
                unsettled_reason: row.7,
                parent_observation: row.8,
                delivered_rev: row.9,
                // 水位要读回来：读成 0 的话「增量重折」每一轮都把整本账重折一遍，
                // 而它的种子（水位之前那些格子）也一律当作没有。
                as_of_seq: row.10,
                ..Default::default()
            },
        );
    }
    let citations: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT kind || '|' || scope || '|' || literal, doc, verdict, priority, block \
       FROM change_ledger_sources",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| SFError::Database(format!("read the change citations: {e}")))?;
    for (identity, doc, verdict, priority, block) in citations {
        table.entry(identity).or_default().sources.insert(
            doc,
            FoldedCitation {
                verdict,
                priority,
                block,
            },
        );
    }
    Ok(table)
}

/// 增量重折：只把水位之后的事实写回账本，水位跟着前进。
///
/// 水位之前那些格子由表自己带进折叠（`seed`），所以一次增量不重折历史；返回改了几行。
/// 没有新事实时一行都不写——空跑不推进水位，否则「读到哪儿了」会追上还没发生的事。
pub async fn project_change_ledger_incremental(pool: &sqlx::PgPool) -> SFResult<u64> {
    use std::collections::BTreeMap;
    let table = read_table_account(pool).await?;
    let since: BTreeMap<String, i64> = table
        .iter()
        .map(|(identity, row)| (identity.clone(), row.as_of_seq))
        .collect();
    let folded = fold_change_account_from(pool, &since, &table).await?;
    let changed: Vec<(&String, &FoldedChangeAccount)> = folded
        .iter()
        .filter(|(identity, row)| {
            table
                .get(*identity)
                .map(|existing| row.as_of_seq > existing.as_of_seq)
                .unwrap_or(true)
        })
        .collect();
    if changed.is_empty() {
        return Ok(0);
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| SFError::Database(format!("begin change projection: {e}")))?;
    for (identity, row) in &changed {
        write_account(&mut tx, identity, row).await?;
    }
    tx.commit()
        .await
        .map_err(|e| SFError::Database(format!("commit change projection: {e}")))?;
    Ok(changed.len() as u64)
}

/// 一行台账的一格分歧：哪条身份、哪一格、表里是什么、流上是什么。
///
/// `None` 是「那一侧没有这一格」——把「没有」印成空字符串，读的人分不出
/// 「流上没有这句话」与「流上说的是空」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDivergence {
    pub identity: String,
    pub column: String,
    pub table: Option<String>,
    pub stream: Option<String>,
}

/// 台账与流逐格比对：空的返回值就是「表是流的一份投影」这句断言的全部证据。
///
/// 表是两半拼起来的：**声明**（title、assertion、first_seen_rev 与每条引用，正本是
/// git 规格的摄入）与**事实**（状态、测量 rev、三个原因、交付）。这里只比事实那一半：
/// 声明格在流上永远是「没有」，拿它们来比是在问流一个它从来不做答的问题——实测
/// 2026-12-09，29,989 格分歧里约 16,500 格是这一类。
pub async fn change_ledger_divergence(pool: &sqlx::PgPool) -> SFResult<Vec<ChangeDivergence>> {
    let stream = fold_change_account(pool).await?;

    let table = read_table_account(pool).await?;
    Ok(diff_change_accounts(&table, &stream))
}

/// 这一行的话有没有一句只能由测量说出：状态离开 `pending`，或带着任何一个测量格。
///
/// 声明先到、测量后到，所以「流里还没有事实」这件事本身不说明账错了；但一条
/// `landed`／带测量格的行若在流里没有事实，那个缺口是投影丢了事实，不是没量。
fn claims_a_measurement(row: &FoldedChangeAccount) -> bool {
    let pending = cog_core::ChangeState::Pending.as_str();
    row.state != pending
        || row.measured_rev.is_some()
        || row.retire_reason.is_some()
        || row.unsettled_reason.is_some()
}

/// 逐格比对两份折出来的账：`table` 是库里的表，`stream` 是从事实折出来的那份。
///
/// 单独一个函数是为了让判据能在没有库的地方反问：折两遍、比一遍，逻辑只有这一处，
/// 读库的那一半只是把表读成同一形状。
pub fn diff_change_accounts(
    table: &std::collections::BTreeMap<String, FoldedChangeAccount>,
    stream: &std::collections::BTreeMap<String, FoldedChangeAccount>,
) -> Vec<ChangeDivergence> {
    use std::collections::BTreeSet;
    let mut out = Vec::new();
    let identities: BTreeSet<&String> = stream.keys().chain(table.keys()).collect();
    for identity in identities {
        let Some(from_stream) = stream.get(identity) else {
            // 流上没有这一条。一条还没有测量的 intake 行（`pending`、没有任何测量格）
            // 不是分歧：声明先到，测量后到，中间这段流里本来就没有事实可折。自称
            // 测量过的行必须有事实——那才是投影丢了的形状。
            if table
                .get(identity)
                .map(claims_a_measurement)
                .unwrap_or(false)
            {
                out.push(ChangeDivergence {
                    identity: identity.clone(),
                    column: "<row>".into(),
                    table: Some("present".into()),
                    stream: None,
                });
            }
            continue;
        };
        let Some(from_table) = table.get(identity) else {
            out.push(ChangeDivergence {
                identity: identity.clone(),
                column: "<row>".into(),
                table: None,
                stream: Some("present".into()),
            });
            continue;
        };
        fn cell(
            identity: &str,
            column: &str,
            table: Option<String>,
            stream: Option<String>,
        ) -> Option<ChangeDivergence> {
            (table != stream).then(|| ChangeDivergence {
                identity: identity.to_string(),
                column: column.to_string(),
                table,
                stream,
            })
        }
        // 只有投递事实、还没有判决事实的身份：状态不是流能回答的那一格。
        let judged = !from_stream.state.is_empty();
        let state_cell = if judged {
            cell(
                identity,
                "state",
                Some(from_table.state.clone()),
                Some(from_stream.state.clone()),
            )
        } else if claims_a_measurement(from_table) {
            Some(ChangeDivergence {
                identity: identity.clone(),
                column: "<row>".into(),
                table: Some("present".into()),
                stream: Some("delivery-only".into()),
            })
        } else {
            None
        };
        out.extend(
            [
                state_cell,
                cell(
                    identity,
                    "measured_rev",
                    from_table.measured_rev.clone(),
                    from_stream.measured_rev.clone(),
                ),
                cell(
                    identity,
                    "retire_reason",
                    from_table.retire_reason.clone(),
                    from_stream.retire_reason.clone(),
                ),
                cell(
                    identity,
                    "unsettled_reason",
                    from_table.unsettled_reason.clone(),
                    from_stream.unsettled_reason.clone(),
                ),
                cell(
                    identity,
                    "parent_observation",
                    from_table.parent_observation.clone(),
                    from_stream.parent_observation.clone(),
                ),
                cell(
                    identity,
                    "delivered_rev",
                    from_table.delivered_rev.clone(),
                    from_stream.delivered_rev.clone(),
                ),
            ]
            .into_iter()
            .flatten(),
        );
    }
    out
}
