//! Document-sync facts: a projection, a writeback proposal, a writeback commit,
//! or a conflict between the private document repository and the cluster wiki.
//!
//! The document body itself lives in the private repository (the source of
//! truth) and in the content-addressed wiki object store. This fact carries
//! only the stable path, revisions, content hashes, and object reference, so
//! the event stream records what happened without storing a second copy of the
//! document.

use serde::{Deserialize, Serialize};

/// Closed set of `DocSyncFact::action` values.
pub const DOC_SYNC_ACTIONS: [&str; 4] = [
    "projected",
    "writeback_proposed",
    "writeback_committed",
    "conflict",
];

/// Closed set of conflict failure reasons.
pub const DOC_SYNC_CONFLICT_REASONS: [&str; 3] =
    ["base_moved", "sha_mismatch", "unverified_bundle"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSyncFact {
    /// One of [`DOC_SYNC_ACTIONS`].
    pub action: String,
    /// Stable repository-relative path (same spelling as `Task.design_docs.doc_path`).
    pub doc_path: String,
    /// Revision projected or committed by a private repository writeback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rev: Option<String>,
    /// Sha256 of the document bytes at `source_rev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Baseline revision of a writeback proposal or conflict (CAS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha256: Option<String>,
    /// Content hash of the proposed bytes/patch; the bytes live in the wiki
    /// object store under `object_ref`, never in the event payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_ref: Option<String>,
    /// Commit created in the private repository by a committed writeback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Where the projection is written in the cluster wiki.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_path: Option<String>,
    /// Why a projection failed or a conflict was raised; closed set when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Task that triggered this fact, carried on the envelope's `task_id` column.
    /// Not serialized: envelope columns do not repeat inside the payload.
    #[serde(skip, default)]
    pub task_id: Option<String>,
    /// Actor that triggered this fact, carried on the envelope's `agent_id`
    /// column. Not serialized for the same reason.
    #[serde(skip, default)]
    pub agent_id: Option<String>,
}

impl DocSyncFact {
    pub fn is_known_action(&self) -> bool {
        DOC_SYNC_ACTIONS.contains(&self.action.as_str())
    }
}
