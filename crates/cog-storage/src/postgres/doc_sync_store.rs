//! Document-sync facts and the state derived from them.
//!
//! `doc_sync` events are the append-only source of truth for synchronization
//! between the private document repository and the cluster wiki. `doc_projection`,
//! `doc_writeback` and `doc_conflict` are folds over those events; they are
//! computed on read so deleting any cache table cannot change the answer.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use cog_core::contract::event_doc_sync::{
    DesignDocStatusReader, DesignDocStatusView, DocRevisionView, DocSyncFact, DocSyncRebuildReport,
    DocWritebackView, DOC_SYNC_ACTIONS, DOC_SYNC_CONFLICT_REASONS,
};
use cog_core::{DesignDocRef, EventLog, EventPayload, EventStore, FactEvent, SFError, SFResult};

use super::event_log::EventLogStore;

/// The current verified projection of one document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocProjection {
    pub doc_path: String,
    pub source_rev: String,
    pub sha256: String,
    pub wiki_path: String,
    pub projected_at: DateTime<Utc>,
    pub first_event_id: String,
}

/// A writeback proposal and whether it is pending, committed, or conflicted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocWriteback {
    pub doc_path: String,
    pub base_rev: String,
    pub base_sha256: String,
    pub proposed_sha256: String,
    pub object_ref: String,
    pub author: String,
    pub state: String,
    pub at: DateTime<Utc>,
}

/// An unresolved writeback conflict; both sides' revisions and hashes are kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocConflict {
    pub doc_path: String,
    pub base_rev: String,
    pub base_sha256: String,
    pub repo_rev: String,
    pub repo_sha256: Option<String>,
    pub wiki_sha256: Option<String>,
    pub reason: String,
    pub at: DateTime<Utc>,
    pub resolved_by: Option<String>,
}

/// The derived synchronization state of every document.
#[derive(Debug, Clone, Default)]
pub struct DocSyncState {
    /// Latest verified projection per `doc_path`.
    pub projections: HashMap<String, DocProjection>,
    /// Every projected revision in event order (audit history).
    pub revisions: Vec<DocProjection>,
    pub writebacks: Vec<DocWriteback>,
    pub conflicts: Vec<DocConflict>,
}

impl DocSyncState {
    pub fn projection(&self, doc_path: &str) -> Option<&DocProjection> {
        self.projections.get(doc_path)
    }

    pub fn has_open_conflict(&self, doc_path: &str) -> bool {
        self.conflicts
            .iter()
            .any(|c| c.doc_path == doc_path && c.resolved_by.is_none())
    }

    /// The state of one task's design reference against this fold.
    pub fn ref_state(&self, reference: &DesignDocRef) -> DocRefState {
        if self.has_open_conflict(&reference.doc_path) {
            return DocRefState::Conflict;
        }
        match self.projections.get(&reference.doc_path) {
            Some(p) if p.source_rev == reference.source_rev && p.sha256 == reference.sha256 => {
                DocRefState::Verified
            }
            Some(_) => DocRefState::Stale,
            None => DocRefState::Unprojected,
        }
    }

    /// Why a reference cannot satisfy the design-document precondition.
    pub fn ref_problem(&self, reference: &DesignDocRef) -> Option<String> {
        if let Some(reason) = reference.malformed_reason() {
            return Some(reason.to_string());
        }
        match self.ref_state(reference) {
            DocRefState::Verified => None,
            DocRefState::Stale => Some(format!(
                "design_docs.stale: {} is projected at a newer revision",
                reference.doc_path
            )),
            DocRefState::Unprojected => Some(format!(
                "design_docs.unprojected: {}@{} is not projected",
                reference.doc_path, reference.source_rev
            )),
            DocRefState::Conflict => Some(format!(
                "design_docs.conflict: {} has an unresolved writeback conflict",
                reference.doc_path
            )),
        }
    }
}

/// Derived state of one `DesignDocRef`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocRefState {
    Verified,
    Stale,
    Unprojected,
    Conflict,
}

impl DocRefState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Stale => "stale",
            Self::Unprojected => "unprojected",
            Self::Conflict => "conflict",
        }
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn require<'a>(value: &'a Option<String>, field: &str) -> SFResult<&'a str> {
    value
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| SFError::Validation(format!("doc_sync.{field} is required")))
}

fn validate_doc_path(path: &str) -> SFResult<()> {
    if path.trim().is_empty()
        || path != path.trim()
        || path.starts_with('/')
        || path.starts_with("./")
        || path.contains('\\')
        || path.split('/').any(|s| s == ".." || s.is_empty())
    {
        return Err(SFError::Validation(format!(
            "doc_sync.doc_path must be a safe repository-relative path: {path:?}"
        )));
    }
    Ok(())
}

/// Check the closed action shape before a fact reaches the stream.
pub fn validate_doc_sync_fact(fact: &DocSyncFact) -> SFResult<()> {
    if !DOC_SYNC_ACTIONS.contains(&fact.action.as_str()) {
        return Err(SFError::Validation(format!(
            "doc_sync.action {:?} is outside the closed set {DOC_SYNC_ACTIONS:?}",
            fact.action
        )));
    }
    validate_doc_path(&fact.doc_path)?;
    for (field, value) in [
        ("source_rev", fact.source_rev.as_deref()),
        ("sha256", fact.sha256.as_deref()),
        ("base_rev", fact.base_rev.as_deref()),
        ("base_sha256", fact.base_sha256.as_deref()),
        ("proposed_sha256", fact.proposed_sha256.as_deref()),
        ("commit", fact.commit.as_deref()),
    ] {
        let invalid_digest = matches!(field, "sha256" | "base_sha256" | "proposed_sha256")
            && value.is_some_and(|v| !is_sha256(v));
        if invalid_digest {
            return Err(SFError::Validation(format!(
                "doc_sync.{field} must be 64 lowercase hex characters"
            )));
        }
    }
    match fact.action.as_str() {
        "projected" => {
            require(&fact.source_rev, "source_rev")?;
            require(&fact.sha256, "sha256")?;
            require(&fact.wiki_path, "wiki_path")?;
        }
        "writeback_proposed" => {
            require(&fact.base_rev, "base_rev")?;
            require(&fact.base_sha256, "base_sha256")?;
            require(&fact.proposed_sha256, "proposed_sha256")?;
            require(&fact.object_ref, "object_ref")?;
        }
        "writeback_committed" => {
            require(&fact.source_rev, "source_rev")?;
            require(&fact.sha256, "sha256")?;
            require(&fact.base_rev, "base_rev")?;
            require(&fact.base_sha256, "base_sha256")?;
            require(&fact.commit, "commit")?;
        }
        "conflict" => {
            require(&fact.base_rev, "base_rev")?;
            require(&fact.base_sha256, "base_sha256")?;
            require(&fact.source_rev, "source_rev")?;
            require(&fact.sha256, "sha256")?;
            let reason = require(&fact.reason, "reason")?;
            if !DOC_SYNC_CONFLICT_REASONS.contains(&reason) {
                return Err(SFError::Validation(format!(
                    "doc_sync.reason {reason:?} is outside the closed set {DOC_SYNC_CONFLICT_REASONS:?}"
                )));
            }
        }
        _ => unreachable!("action membership was checked above"),
    }
    Ok(())
}

/// Append one `doc_sync` fact. Replays with the same idempotency key are no-ops.
pub async fn record_doc_sync(
    pool: &PgPool,
    writer: &str,
    mut fact: DocSyncFact,
) -> SFResult<String> {
    validate_doc_sync_fact(&fact)?;
    if fact.agent_id.as_deref().is_none_or(|a| a.trim().is_empty()) {
        fact.agent_id = Some(writer.to_string());
    }
    let store = EventLogStore::new(pool.clone(), writer);
    let event_id = <EventLogStore as EventLog>::next_event_id(&store);
    let mut event = FactEvent::new(EventPayload::DocSync(fact));
    event.event_id = Some(event_id.clone());
    EventStore::append(&store, event).await?;
    Ok(event_id)
}

#[derive(sqlx::FromRow)]
struct EventRow {
    event_id: String,
    at: DateTime<Utc>,
    agent_id: String,
    task_id: Option<String>,
    attributes: String,
}

/// Fold every `doc_sync` fact in the stream into the synchronization state,
/// reading on a caller-provided connection (for use inside a transaction).
pub async fn doc_sync_state_on(conn: &mut PgConnection) -> SFResult<DocSyncState> {
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT event_id, at, agent_id, task_id, attributes \
           FROM cogneva_event WHERE kind = 'doc_sync' \
          ORDER BY at ASC, event_id ASC",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    let mut state = DocSyncState::default();
    for row in rows {
        let mut fact: DocSyncFact = serde_json::from_str(&row.attributes).map_err(|e| {
            SFError::Validation(format!("doc_sync {} undecodable: {e}", row.event_id))
        })?;
        fact.agent_id = Some(row.agent_id.clone());
        fact.task_id = row.task_id.clone();
        validate_doc_sync_fact(&fact)?;
        match fact.action.as_str() {
            "projected" => {
                let projection = DocProjection {
                    doc_path: fact.doc_path.clone(),
                    source_rev: fact.source_rev.clone().unwrap_or_default(),
                    sha256: fact.sha256.clone().unwrap_or_default(),
                    wiki_path: fact.wiki_path.clone().unwrap_or_default(),
                    projected_at: row.at,
                    first_event_id: row.event_id.clone(),
                };
                state.revisions.push(projection.clone());
                state.projections.insert(fact.doc_path.clone(), projection);
            }
            "writeback_proposed" => {
                let proposed = fact.proposed_sha256.clone().unwrap_or_default();
                state.writebacks.retain(|w| {
                    !(w.doc_path == fact.doc_path
                        && w.proposed_sha256 == proposed
                        && w.base_rev == fact.base_rev.clone().unwrap_or_default())
                });
                state.writebacks.push(DocWriteback {
                    doc_path: fact.doc_path.clone(),
                    base_rev: fact.base_rev.clone().unwrap_or_default(),
                    base_sha256: fact.base_sha256.clone().unwrap_or_default(),
                    proposed_sha256: proposed,
                    object_ref: fact.object_ref.clone().unwrap_or_default(),
                    author: row.agent_id.clone(),
                    state: "pending".into(),
                    at: row.at,
                });
            }
            "writeback_committed" => {
                let base_rev = fact.base_rev.clone().unwrap_or_default();
                let base_sha = fact.base_sha256.clone().unwrap_or_default();
                let new_sha = fact.sha256.clone().unwrap_or_default();
                let mut matched = false;
                for writeback in state.writebacks.iter_mut().rev() {
                    if writeback.doc_path == fact.doc_path
                        && writeback.base_rev == base_rev
                        && writeback.base_sha256 == base_sha
                        && (writeback.proposed_sha256 == new_sha || writeback.state == "pending")
                    {
                        writeback.state = "committed".into();
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    state.writebacks.push(DocWriteback {
                        doc_path: fact.doc_path.clone(),
                        base_rev: base_rev.clone(),
                        base_sha256: base_sha,
                        proposed_sha256: new_sha,
                        object_ref: String::new(),
                        author: row.agent_id.clone(),
                        state: "committed".into(),
                        at: row.at,
                    });
                }
                // A writeback based on the new repository revision resolves the
                // old conflict raised when that revision moved ahead.
                for conflict in state.conflicts.iter_mut() {
                    if conflict.doc_path == fact.doc_path
                        && conflict.resolved_by.is_none()
                        && conflict.repo_rev == base_rev
                    {
                        conflict.resolved_by = Some(row.event_id.clone());
                    }
                }
            }
            "conflict" => {
                let base_rev = fact.base_rev.clone().unwrap_or_default();
                let base_sha = fact.base_sha256.clone().unwrap_or_default();
                for writeback in state.writebacks.iter_mut().rev() {
                    if writeback.doc_path == fact.doc_path
                        && writeback.base_rev == base_rev
                        && writeback.base_sha256 == base_sha
                        && writeback.state == "pending"
                    {
                        writeback.state = "conflict".into();
                        break;
                    }
                }
                state.conflicts.push(DocConflict {
                    doc_path: fact.doc_path.clone(),
                    base_rev,
                    base_sha256: base_sha.clone(),
                    repo_rev: fact.source_rev.clone().unwrap_or_default(),
                    repo_sha256: fact.sha256.clone(),
                    // The event does not carry the wiki bytes hash; do not
                    // fabricate it from the stale baseline.
                    wiki_sha256: None,
                    reason: fact.reason.clone().unwrap_or_default(),
                    at: row.at,
                    resolved_by: None,
                });
            }
            other => {
                return Err(SFError::Validation(format!(
                    "doc_sync action {other:?} is not a known action"
                )))
            }
        }
    }
    Ok(state)
}

/// Rebuild the materialized `doc_projection`, `doc_revision`, `doc_writeback`,
/// `doc_conflict` and `doc_sync_watermark` tables from the append-only stream.
pub async fn rebuild_doc_sync_projections(pool: &PgPool) -> SFResult<DocSyncRebuildReport> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    let state = doc_sync_state_on(&mut tx).await?;
    let last_event_id: Option<String> = sqlx::query_scalar(
        "SELECT event_id FROM cogneva_event WHERE kind = 'doc_sync' \
         ORDER BY at DESC, event_id DESC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    for table in [
        "doc_projection",
        "doc_revision",
        "doc_writeback",
        "doc_conflict",
        "doc_sync_watermark",
    ] {
        sqlx::query(&format!("DELETE FROM {table}"))
            .execute(&mut *tx)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
    }
    for projection in state.projections.values() {
        sqlx::query(
            "INSERT INTO doc_projection \
             (doc_path, source_rev, sha256, wiki_path, projected_at, first_event_id, watermark_event_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(&projection.doc_path)
        .bind(&projection.source_rev)
        .bind(&projection.sha256)
        .bind(&projection.wiki_path)
        .bind(projection.projected_at)
        .bind(&projection.first_event_id)
        .bind(&projection.first_event_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    for revision in &state.revisions {
        sqlx::query(
            "INSERT INTO doc_revision \
             (doc_path, source_rev, sha256, wiki_path, projected_at, first_event_id) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(&revision.doc_path)
        .bind(&revision.source_rev)
        .bind(&revision.sha256)
        .bind(&revision.wiki_path)
        .bind(revision.projected_at)
        .bind(&revision.first_event_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    for writeback in &state.writebacks {
        sqlx::query(
            "INSERT INTO doc_writeback \
             (doc_path, base_rev, base_sha256, proposed_sha256, object_ref, author, state, at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
        )
        .bind(&writeback.doc_path)
        .bind(&writeback.base_rev)
        .bind(&writeback.base_sha256)
        .bind(&writeback.proposed_sha256)
        .bind(&writeback.object_ref)
        .bind(&writeback.author)
        .bind(&writeback.state)
        .bind(writeback.at)
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    for conflict in &state.conflicts {
        sqlx::query(
            "INSERT INTO doc_conflict \
             (doc_path, base_rev, base_sha256, repo_rev, repo_sha256, wiki_sha256, reason, at, resolved_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) ON CONFLICT DO NOTHING",
        )
        .bind(&conflict.doc_path)
        .bind(&conflict.base_rev)
        .bind(&conflict.base_sha256)
        .bind(&conflict.repo_rev)
        .bind(&conflict.repo_sha256)
        .bind(&conflict.wiki_sha256)
        .bind(&conflict.reason)
        .bind(conflict.at)
        .bind(&conflict.resolved_by)
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    sqlx::query(
        "INSERT INTO doc_sync_watermark (singleton, last_event_id, rebuilt_at) VALUES (TRUE, $1, $2)",
    )
    .bind(&last_event_id)
    .bind(Utc::now())
    .execute(&mut *tx)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(DocSyncRebuildReport {
        projections: state.projections.len(),
        revisions: state.revisions.len(),
        writebacks: state.writebacks.len(),
        conflicts: state.conflicts.len(),
        last_event_id,
    })
}

/// Fold every `doc_sync` fact in the stream into the synchronization state.
pub async fn doc_sync_state(pool: &PgPool) -> SFResult<DocSyncState> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    doc_sync_state_on(&mut conn).await
}

/// Whether a task may enter `completed` and whether its semantic verdict and
/// independent verifier evidence cite exactly the same document revisions.
///
/// Every design reference carried by the task must still be `verified` (its
/// projected rev and sha256 agree with the task, and no conflict is open) and
/// must appear in the evidence with the same `(doc_path, source_rev, sha256)`.
/// A stale reference cannot be made green by an old verdict or verifier run.
pub fn design_docs_allow_completion(
    task: &cog_core::Task,
    state: &DocSyncState,
    verdict_evidence: &[DesignDocRef],
    verifier_evidence: &[DesignDocRef],
) -> SFResult<()> {
    for cited in verdict_evidence.iter().chain(verifier_evidence.iter()) {
        if !task.design_docs.iter().any(|reference| {
            cited.doc_path == reference.doc_path
                && cited.source_rev == reference.source_rev
                && cited.sha256 == reference.sha256
        }) {
            return Err(SFError::Validation(format!(
                "task {} cannot be completed: evidence cites unverified reference {}@{}",
                task.id, cited.doc_path, cited.source_rev
            )));
        }
    }
    for reference in &task.design_docs {
        if let Some(problem) = state.ref_problem(reference) {
            return Err(SFError::Validation(format!(
                "task {} cannot be completed: {problem}",
                task.id
            )));
        }
        for (label, evidence) in [
            ("semantic verdict", verdict_evidence),
            ("verifier", verifier_evidence),
        ] {
            if !evidence.iter().any(|cited| {
                cited.doc_path == reference.doc_path
                    && cited.source_rev == reference.source_rev
                    && cited.sha256 == reference.sha256
            }) {
                return Err(SFError::Validation(format!(
                    "task {} cannot be completed: the {label} did not cite {}@{} {}",
                    task.id, reference.doc_path, reference.source_rev, reference.sha256
                )));
            }
        }
    }
    Ok(())
}

/// Parse the completion evidence attached to a task result. The evidence is
/// carried on the result, not in a separate mutable table, so every completion
/// path (HTTP and internal executor) is judged against the same facts.
fn completion_evidence_from_result(
    result: Option<&serde_json::Value>,
) -> SFResult<(Vec<DesignDocRef>, Vec<DesignDocRef>)> {
    let Some(evidence) = result
        .and_then(|r| r.get("design_doc_evidence"))
        .filter(|v| v.is_object())
    else {
        return Err(SFError::Validation(
            "task cites design documents and needs verdict and verifier design-document evidence"
                .into(),
        ));
    };
    let parse_list = |key: &str| -> SFResult<Vec<DesignDocRef>> {
        let value = evidence
            .get(key)
            .ok_or_else(|| SFError::Validation(format!("design_doc_evidence.{key} is required")))?;
        serde_json::from_value(value.clone()).map_err(|e| {
            SFError::Validation(format!("design_doc_evidence.{key} is malformed: {e}"))
        })
    };
    Ok((parse_list("verdict")?, parse_list("verifier")?))
}

/// Completion gate combining the live projection state with the verdict and
/// verifier evidence carried on the task result.
pub fn design_docs_allow_completion_with_result(
    task: &cog_core::Task,
    state: &DocSyncState,
    result: Option<&serde_json::Value>,
) -> SFResult<()> {
    if task.design_docs.is_empty() {
        return Ok(());
    }
    let (verdict, verifier) = completion_evidence_from_result(result)?;
    design_docs_allow_completion(task, state, &verdict, &verifier)
}

/// State of one reference against the current stream.
pub async fn doc_ref_state(pool: &PgPool, reference: &DesignDocRef) -> SFResult<DocRefState> {
    if reference.malformed_reason().is_some() {
        return Ok(DocRefState::Unprojected);
    }
    Ok(doc_sync_state(pool).await?.ref_state(reference))
}

/// Derive one reference's read-face status from the stream fold.
pub fn design_doc_status_view(
    state: &DocSyncState,
    reference: &DesignDocRef,
) -> DesignDocStatusView {
    let state_word = state.ref_state(reference).as_str().to_string();
    let wiki_path = state
        .projection(&reference.doc_path)
        .map(|p| p.wiki_path.clone());
    DesignDocStatusView {
        state: state_word,
        wiki_path,
        problem: state.ref_problem(reference),
    }
}

/// PostgreSQL-backed [`DesignDocStatusReader`] used by task doors and cards.
pub struct PgDesignDocStatusReader {
    pool: PgPool,
}

impl PgDesignDocStatusReader {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait::async_trait]
impl DesignDocStatusReader for PgDesignDocStatusReader {
    async fn design_doc_status(&self, reference: &DesignDocRef) -> SFResult<DesignDocStatusView> {
        let state = doc_sync_state(&self.pool).await?;
        Ok(design_doc_status_view(&state, reference))
    }

    async fn design_doc_statuses(
        &self,
        references: &[DesignDocRef],
    ) -> SFResult<Vec<DesignDocStatusView>> {
        let state = doc_sync_state(&self.pool).await?;
        Ok(references
            .iter()
            .map(|reference| design_doc_status_view(&state, reference))
            .collect())
    }

    async fn design_doc_revisions(&self) -> SFResult<Vec<DocRevisionView>> {
        let state = doc_sync_state(&self.pool).await?;
        Ok(state
            .revisions
            .into_iter()
            .map(|p| DocRevisionView {
                doc_path: p.doc_path,
                source_rev: p.source_rev,
                sha256: p.sha256,
                wiki_path: p.wiki_path,
                projected_at: p.projected_at.to_rfc3339(),
                first_event_id: p.first_event_id,
            })
            .collect())
    }

    async fn rebuild_projections(&self) -> SFResult<DocSyncRebuildReport> {
        rebuild_doc_sync_projections(&self.pool).await
    }

    async fn pending_writebacks(&self) -> SFResult<Vec<DocWritebackView>> {
        let state = doc_sync_state(&self.pool).await?;
        Ok(state
            .writebacks
            .into_iter()
            .filter(|w| w.state == "pending")
            .map(|w| DocWritebackView {
                doc_path: w.doc_path,
                base_rev: w.base_rev,
                base_sha256: w.base_sha256,
                proposed_sha256: w.proposed_sha256,
                object_ref: w.object_ref,
                author: w.author,
                at: w.at.to_rfc3339(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    #[test]
    fn a_reference_is_verified_only_when_rev_hash_and_wiki_projection_agree() {
        let mut state = DocSyncState::default();
        let reference = DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "abc123".into(),
            sha256: sha('a'),
        };
        assert_eq!(state.ref_state(&reference), DocRefState::Unprojected);
        state.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: "abc123".into(),
                sha256: sha('a'),
                wiki_path: format!("design-docs/{}", reference.doc_path),
                projected_at: Utc::now(),
                first_event_id: "E1".into(),
            },
        );
        assert_eq!(state.ref_state(&reference), DocRefState::Verified);
        assert!(state.ref_problem(&reference).is_none());

        // The document advanced to a newer revision: the old reference is stale.
        state.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: "def456".into(),
                sha256: sha('b'),
                wiki_path: format!("design-docs/{}", reference.doc_path),
                projected_at: Utc::now(),
                first_event_id: "E2".into(),
            },
        );
        assert_eq!(state.ref_state(&reference), DocRefState::Stale);
        assert!(state.ref_problem(&reference).unwrap().contains("stale"));

        // An open writeback conflict outranks a matching projection.
        state.conflicts.push(DocConflict {
            doc_path: reference.doc_path.clone(),
            base_rev: "def456".into(),
            base_sha256: sha('b'),
            repo_rev: "ghi789".into(),
            repo_sha256: Some(sha('c')),
            wiki_sha256: Some(sha('b')),
            reason: "base_moved".into(),
            at: Utc::now(),
            resolved_by: None,
        });
        assert_eq!(state.ref_state(&reference), DocRefState::Conflict);
    }

    #[test]
    fn an_old_reference_cannot_be_completed_without_matching_verdict_and_verifier_evidence() {
        let reference = DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "abc123".into(),
            sha256: sha('a'),
        };
        let mut task = cog_core::Task::new(
            "t-1",
            cog_core::TaskType::Custom("ledger_item".into()),
            serde_json::json!({}),
        );
        task.design_docs = vec![reference.clone()];
        let state = DocSyncState::default();
        // Legacy task with no references is not blocked by this gate.
        let legacy = cog_core::Task::new(
            "t-legacy",
            cog_core::TaskType::DagNode,
            serde_json::json!({}),
        );
        assert!(design_docs_allow_completion(&legacy, &state, &[], &[]).is_ok());
        // No projection yet: cannot be completed and no old evidence can pass it.
        assert!(design_docs_allow_completion(
            &task,
            &state,
            std::slice::from_ref(&reference),
            std::slice::from_ref(&reference)
        )
        .is_err());
        let mut projected = state.clone();
        projected.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: reference.source_rev.clone(),
                sha256: reference.sha256.clone(),
                wiki_path: "design-docs/internal-docs/design.md".into(),
                projected_at: Utc::now(),
                first_event_id: "E1".into(),
            },
        );
        // Verified projection but missing verifier evidence is refused.
        assert!(design_docs_allow_completion(
            &task,
            &projected,
            std::slice::from_ref(&reference),
            &[]
        )
        .is_err());
        // Same rev and sha in both verdict and verifier evidence passes.
        assert!(design_docs_allow_completion(
            &task,
            &projected,
            std::slice::from_ref(&reference),
            std::slice::from_ref(&reference)
        )
        .is_ok());
        // Document advances: the old reference is stale and cannot complete.
        let mut moved = projected.clone();
        moved.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: "def456".into(),
                sha256: sha('b'),
                wiki_path: "design-docs/internal-docs/design.md".into(),
                projected_at: Utc::now(),
                first_event_id: "E2".into(),
            },
        );
        assert!(design_docs_allow_completion(
            &task,
            &moved,
            std::slice::from_ref(&reference),
            std::slice::from_ref(&reference)
        )
        .is_err());
    }

    #[test]
    fn completion_evidence_on_the_result_must_match_the_task_reference() {
        let reference = DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "abc123".into(),
            sha256: sha('a'),
        };
        let mut task = cog_core::Task::new(
            "t-evidence",
            cog_core::TaskType::Custom("ledger_item".into()),
            serde_json::json!({}),
        );
        task.design_docs = vec![reference.clone()];
        let mut state = DocSyncState::default();
        state.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: reference.source_rev.clone(),
                sha256: reference.sha256.clone(),
                wiki_path: "design-docs/internal-docs/design.md".into(),
                projected_at: Utc::now(),
                first_event_id: "E1".into(),
            },
        );
        // No evidence on the result is refused even when the projection is verified.
        assert!(design_docs_allow_completion_with_result(&task, &state, None).is_err());
        let without_verifier = serde_json::json!({
            "design_doc_evidence": {"verdict": [reference], "verifier": []}
        });
        assert!(
            design_docs_allow_completion_with_result(&task, &state, Some(&without_verifier))
                .is_err()
        );
        let matching = serde_json::json!({
            "design_doc_evidence": {
                "verdict": [reference],
                "verifier": [reference]
            }
        });
        assert!(design_docs_allow_completion_with_result(&task, &state, Some(&matching)).is_ok());
        let legacy =
            cog_core::Task::new("legacy", cog_core::TaskType::DagNode, serde_json::json!({}));
        assert!(design_docs_allow_completion_with_result(&legacy, &state, None).is_ok());
    }

    #[test]
    fn the_read_face_reports_the_projection_path_and_why_a_reference_is_not_verified() {
        let reference = DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "abc123".into(),
            sha256: sha('a'),
        };
        let mut state = DocSyncState::default();
        let unprojected = design_doc_status_view(&state, &reference);
        assert_eq!(unprojected.state, "unprojected");
        assert!(unprojected
            .problem
            .as_deref()
            .unwrap()
            .contains("unprojected"));
        assert!(unprojected.wiki_path.is_none());

        state.projections.insert(
            reference.doc_path.clone(),
            DocProjection {
                doc_path: reference.doc_path.clone(),
                source_rev: reference.source_rev.clone(),
                sha256: reference.sha256.clone(),
                wiki_path: "design-docs/internal-docs/design.md".into(),
                projected_at: Utc::now(),
                first_event_id: "E1".into(),
            },
        );
        let verified = design_doc_status_view(&state, &reference);
        assert_eq!(verified.state, "verified");
        assert_eq!(
            verified.wiki_path.as_deref(),
            Some("design-docs/internal-docs/design.md")
        );
        assert!(verified.problem.is_none());

        state
            .projections
            .get_mut(&reference.doc_path)
            .unwrap()
            .source_rev = "newer".into();
        let stale = design_doc_status_view(&state, &reference);
        assert_eq!(stale.state, "stale");
        assert!(stale.problem.unwrap().contains("stale"));
    }

    #[test]
    fn a_malformed_reference_is_refused_before_it_reaches_the_ledger() {
        let bad = DesignDocRef {
            doc_path: "../escape.md".into(),
            source_rev: "abc".into(),
            sha256: sha('a'),
        };
        assert!(bad.malformed_reason().is_some());

        let fact = DocSyncFact {
            action: "projected".into(),
            doc_path: "internal-docs/design.md".into(),
            source_rev: Some("abc123".into()),
            sha256: Some(sha('a')),
            base_rev: None,
            base_sha256: None,
            proposed_sha256: None,
            object_ref: None,
            commit: None,
            wiki_path: Some("design-docs/internal-docs/design.md".into()),
            reason: None,
            task_id: None,
            agent_id: None,
        };
        assert!(validate_doc_sync_fact(&fact).is_ok());
        let mut missing_rev = fact.clone();
        missing_rev.source_rev = None;
        assert!(validate_doc_sync_fact(&missing_rev).is_err());
        let mut bad_action = fact;
        bad_action.action = "overwritten".into();
        assert!(validate_doc_sync_fact(&bad_action).is_err());
    }
}
