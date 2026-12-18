//! Bidirectional synchronization between the private document repository (the
//! source of truth) and the cluster wiki (a runtime projection).
//!
//! The repository-to-wiki direction writes each document's bytes under
//! `design-docs/<doc_path>`, reads them back, and emits a `projected` fact only
//! when the read-back bytes hash to the source sha256. The wiki-to-repository
//! direction accepts a proposal carrying its baseline `(base_rev, base_sha256)`
//! and commits it only when the private repository is still at that baseline;
//! otherwise it emits a `conflict` fact and leaves both sides untouched.

use async_trait::async_trait;
use cog_core::contract::event_doc_sync::DocSyncFact;
use cog_core::{DesignDocRef, SFError, SFResult, WikiBackend};
use sha2::{Digest, Sha256};

/// Whether `text` is a 64-character lowercase hexadecimal sha256.
pub(crate) fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Lowercase hex sha256 of the exact document bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A document as it exists at one immutable revision in the private repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDocument {
    pub doc_path: String,
    pub source_rev: String,
    pub content: String,
}

impl RepoDocument {
    pub fn sha256(&self) -> String {
        sha256_hex(self.content.as_bytes())
    }
}

/// One snapshot of the private repository: the revision and its documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoHead {
    pub source_rev: String,
    pub documents: Vec<RepoDocument>,
}

/// Result of a writeback commit attempt in the private repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoCommitOutcome {
    Committed {
        commit: String,
        source_rev: String,
        sha256: String,
    },
    /// The current document no longer matches the proposal's baseline.
    Conflict(RepoDocument),
}

/// Repository access used by the synchronization engine.
///
/// The private credentials and repository transport live behind this trait;
/// the public tree only holds the generic protocol.
#[async_trait]
pub trait DocumentRepository: Send + Sync {
    /// The current snapshot of documents and the revision they belong to.
    async fn snapshot(&self) -> SFResult<RepoHead>;

    /// Read one document at the repository's current revision.
    async fn read(&self, doc_path: &str) -> SFResult<RepoDocument>;

    /// Commit `content` at `doc_path` only when the current revision and sha256
    /// still equal the expected baseline.
    async fn commit(
        &self,
        doc_path: &str,
        expected_base_rev: &str,
        expected_base_sha256: &str,
        content: &str,
    ) -> SFResult<RepoCommitOutcome>;
}

/// The wiki path a design document is projected to.
pub fn wiki_path_for(doc_path: &str) -> String {
    format!("design-docs/{doc_path}")
}

pub(crate) fn safe_doc_path(doc_path: &str) -> SFResult<()> {
    let reference = DesignDocRef {
        doc_path: doc_path.to_string(),
        source_rev: "x".into(),
        sha256: "0".repeat(64),
    };
    if let Some(reason) = reference.malformed_reason() {
        return Err(SFError::Validation(reason.to_string()));
    }
    if !doc_path.starts_with("internal-docs/")
        && !doc_path.starts_with("specs/")
        && !doc_path.starts_with("principles/")
    {
        return Err(SFError::Validation(format!(
            "design-doc path {doc_path:?} is outside the document roots"
        )));
    }
    Ok(())
}

/// Project one document into the wiki and return the verified `projected`
/// fact. Shared by the resident service and the host-driven bundle projector.
pub async fn project_document(
    wiki: &dyn WikiBackend,
    doc: &RepoDocument,
    agent_id: Option<&str>,
    task_id: Option<&str>,
) -> SFResult<DocSyncFact> {
    safe_doc_path(&doc.doc_path)?;
    let expected = doc.sha256();
    let wiki_path = wiki_path_for(&doc.doc_path);
    // Preserve the previously projected revision before replacing the current
    // page: an advanced document must not silently erase the bytes old task
    // verdicts and audits were judged against. A replay of the same bytes
    // does not rewrite the page.
    let existing = match wiki.read_document(&wiki_path).await {
        Ok(page) => Some(page),
        Err(error) => {
            tracing::debug!(
                doc_path = %doc.doc_path,
                error = %error,
                "wiki page was not readable before projection"
            );
            None
        }
    };
    let already_current = existing
        .as_ref()
        .is_some_and(|page| page.content == doc.content);
    if !already_current {
        if let Some(existing) = existing.as_ref() {
            let old_sha = sha256_hex(existing.content.as_bytes());
            let history_path = format!("design-docs/.history/{}.{}.md", doc.doc_path, old_sha);
            wiki.ingest_document(&history_path, existing.content.as_str())
                .await?;
        }
        wiki.ingest_document(&wiki_path, doc.content.as_str())
            .await?;
    }
    let read_back = wiki.read_document(&wiki_path).await?;
    let written = sha256_hex(read_back.content.as_bytes());
    if written != expected {
        return Err(SFError::Validation(format!(
            "wiki projection of {} has sha256 {written}, expected {expected}",
            doc.doc_path
        )));
    }
    Ok(DocSyncFact {
        action: "projected".into(),
        doc_path: doc.doc_path.clone(),
        source_rev: Some(doc.source_rev.clone()),
        sha256: Some(expected),
        base_rev: None,
        base_sha256: None,
        proposed_sha256: None,
        object_ref: None,
        commit: None,
        wiki_path: Some(wiki_path),
        reason: None,
        task_id: task_id.map(str::to_string),
        agent_id: agent_id.map(str::to_string),
    })
}

/// Build a `writeback_proposed` fact from a wiki edit carrying its baseline.
#[allow(clippy::too_many_arguments)]
pub fn propose_writeback(
    doc_path: &str,
    content: &str,
    base_rev: &str,
    base_sha256: &str,
    object_ref: &str,
    agent_id: Option<&str>,
    task_id: Option<&str>,
) -> SFResult<DocSyncFact> {
    safe_doc_path(doc_path)?;
    if base_rev.trim().is_empty() || !is_sha256_hex(base_sha256) {
        return Err(SFError::Validation(
            "a writeback proposal needs its base revision and base sha256".into(),
        ));
    }
    if object_ref.trim().is_empty() {
        return Err(SFError::Validation(
            "a writeback proposal needs an object reference for its bytes".into(),
        ));
    }
    Ok(DocSyncFact {
        action: "writeback_proposed".into(),
        doc_path: doc_path.to_string(),
        source_rev: None,
        sha256: None,
        base_rev: Some(base_rev.to_string()),
        base_sha256: Some(base_sha256.to_string()),
        proposed_sha256: Some(sha256_hex(content.as_bytes())),
        object_ref: Some(object_ref.to_string()),
        commit: None,
        wiki_path: Some(wiki_path_for(doc_path)),
        reason: None,
        task_id: task_id.map(str::to_string),
        agent_id: agent_id.map(str::to_string),
    })
}

/// The synchronization engine operating on one repository and one wiki.
pub struct DocSyncEngine<'a> {
    pub repository: &'a dyn DocumentRepository,
    pub wiki: &'a dyn WikiBackend,
}

impl<'a> DocSyncEngine<'a> {
    pub fn new(repository: &'a dyn DocumentRepository, wiki: &'a dyn WikiBackend) -> Self {
        Self { repository, wiki }
    }

    /// Project every document in the repository snapshot into the wiki,
    /// returning one `projected` fact per verified write.
    pub(crate) async fn write_wiki_and_verify(
        &self,
        doc: &RepoDocument,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<DocSyncFact> {
        project_document(self.wiki, doc, agent_id, task_id).await
    }

    /// Project the current repository snapshot into the cluster wiki.
    pub async fn project_snapshot(
        &self,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        let head = self.repository.snapshot().await?;
        if head.source_rev.trim().is_empty() {
            return Err(SFError::Validation(
                "repository snapshot has no source revision".into(),
            ));
        }
        let mut facts = Vec::with_capacity(head.documents.len());
        for doc in &head.documents {
            let mut doc = doc.clone();
            if doc.source_rev.trim().is_empty() {
                doc.source_rev = head.source_rev.clone();
            }
            facts.push(self.write_wiki_and_verify(&doc, agent_id, task_id).await?);
        }
        Ok(facts)
    }

    /// Build a `writeback_proposed` fact from a wiki edit carrying its baseline.
    #[allow(clippy::too_many_arguments)]
    pub fn propose_writeback(
        &self,
        doc_path: &str,
        content: &str,
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<DocSyncFact> {
        propose_writeback(
            doc_path,
            content,
            base_rev,
            base_sha256,
            object_ref,
            agent_id,
            task_id,
        )
    }

    fn conflict_fact(
        doc_path: &str,
        base_rev: &str,
        base_sha256: &str,
        current: &RepoDocument,
        reason: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> DocSyncFact {
        DocSyncFact {
            action: "conflict".into(),
            doc_path: doc_path.to_string(),
            source_rev: Some(current.source_rev.clone()),
            sha256: Some(current.sha256()),
            base_rev: Some(base_rev.to_string()),
            base_sha256: Some(base_sha256.to_string()),
            proposed_sha256: None,
            object_ref: None,
            commit: None,
            wiki_path: None,
            reason: Some(reason.to_string()),
            task_id: task_id.map(str::to_string),
            agent_id: agent_id.map(str::to_string),
        }
    }

    /// Resolve a principle writeback only after its sealed bundle verifies.
    ///
    /// A principle proposal that arrives as unsigned or tampered bytes, or whose
    /// signature does not verify under `verifying_key_b64`, produces a
    /// `conflict(unverified_bundle)` fact and never reaches `writeback_committed`.
    pub async fn resolve_principle_writeback(
        &self,
        proposal: &DocSyncFact,
        sealed_envelope: &[u8],
        verifying_key_b64: &str,
    ) -> SFResult<Vec<DocSyncFact>> {
        match cog_core::open_sealed(sealed_envelope, verifying_key_b64) {
            Ok(payload) => {
                let content = String::from_utf8(payload).map_err(|e| {
                    SFError::Validation(format!("sealed bundle payload is not UTF-8: {e}"))
                })?;
                self.resolve_writeback(proposal, &content).await
            }
            Err(error) => {
                safe_doc_path(&proposal.doc_path)?;
                let current = self.repository.read(&proposal.doc_path).await?;
                let base_rev = proposal.base_rev.as_deref().unwrap_or_default();
                let base_sha = proposal.base_sha256.as_deref().unwrap_or_default();
                let _ = error;
                let fact = Self::conflict_fact(
                    &proposal.doc_path,
                    base_rev,
                    base_sha,
                    &current,
                    "unverified_bundle",
                    proposal.agent_id.as_deref(),
                    proposal.task_id.as_deref(),
                );
                Ok(vec![fact])
            }
        }
    }

    /// Resolve a writeback proposal against the private repository with CAS.
    ///
    /// On success this returns `[writeback_committed, projected]`; on a stale
    /// baseline or a content hash mismatch it returns `[conflict]` and changes
    /// neither the private repository nor the wiki.
    pub async fn resolve_writeback(
        &self,
        proposal: &DocSyncFact,
        proposed_content: &str,
    ) -> SFResult<Vec<DocSyncFact>> {
        if proposal.action != "writeback_proposed" {
            return Err(SFError::Validation(
                "resolve_writeback expects a writeback_proposed fact".into(),
            ));
        }
        safe_doc_path(&proposal.doc_path)?;
        let base_rev = proposal.base_rev.as_deref().unwrap_or_default();
        let base_sha = proposal.base_sha256.as_deref().unwrap_or_default();
        let proposed_sha = proposal.proposed_sha256.as_deref().unwrap_or_default();
        let object_ref = proposal.object_ref.as_deref().unwrap_or_default();
        if base_rev.is_empty() || base_sha.len() != 64 || proposed_sha.len() != 64 {
            return Err(SFError::Validation(
                "writeback proposal is missing its baseline or content hash".into(),
            ));
        }
        if sha256_hex(proposed_content.as_bytes()) != proposed_sha {
            let current = self.repository.read(&proposal.doc_path).await?;
            return Ok(vec![Self::conflict_fact(
                &proposal.doc_path,
                base_rev,
                base_sha,
                &current,
                "sha_mismatch",
                proposal.agent_id.as_deref(),
                proposal.task_id.as_deref(),
            )]);
        }
        let current = self.repository.read(&proposal.doc_path).await?;
        let current_sha = current.sha256();
        if current.source_rev != base_rev || current_sha != base_sha {
            return Ok(vec![Self::conflict_fact(
                &proposal.doc_path,
                base_rev,
                base_sha,
                &current,
                "base_moved",
                proposal.agent_id.as_deref(),
                proposal.task_id.as_deref(),
            )]);
        }
        match self
            .repository
            .commit(&proposal.doc_path, base_rev, base_sha, proposed_content)
            .await?
        {
            RepoCommitOutcome::Conflict(now) => Ok(vec![Self::conflict_fact(
                &proposal.doc_path,
                base_rev,
                base_sha,
                &now,
                "base_moved",
                proposal.agent_id.as_deref(),
                proposal.task_id.as_deref(),
            )]),
            RepoCommitOutcome::Committed {
                commit,
                source_rev,
                sha256,
            } => {
                let committed = DocSyncFact {
                    action: "writeback_committed".into(),
                    doc_path: proposal.doc_path.clone(),
                    source_rev: Some(source_rev.clone()),
                    sha256: Some(sha256.clone()),
                    base_rev: Some(base_rev.to_string()),
                    base_sha256: Some(base_sha.to_string()),
                    proposed_sha256: None,
                    object_ref: Some(object_ref.to_string()),
                    commit: Some(commit),
                    wiki_path: None,
                    reason: None,
                    task_id: proposal.task_id.clone(),
                    agent_id: proposal.agent_id.clone(),
                };
                let doc = RepoDocument {
                    doc_path: proposal.doc_path.clone(),
                    source_rev,
                    content: proposed_content.to_string(),
                };
                let projected = self
                    .write_wiki_and_verify(
                        &doc,
                        proposal.agent_id.as_deref(),
                        proposal.task_id.as_deref(),
                    )
                    .await?;
                Ok(vec![committed, projected])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{SearchTier, WikiDocument};
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeRepo {
        rev: Mutex<u64>,
        docs: Mutex<HashMap<String, String>>,
    }

    impl FakeRepo {
        fn seed(&self, path: &str, content: &str) {
            self.docs
                .lock()
                .unwrap()
                .insert(path.into(), content.into());
            *self.rev.lock().unwrap() += 1;
        }
        fn current_rev(&self) -> String {
            format!("rev{}", *self.rev.lock().unwrap())
        }
    }

    #[async_trait]
    impl DocumentRepository for FakeRepo {
        async fn snapshot(&self) -> SFResult<RepoHead> {
            let rev = self.current_rev();
            let docs = self.docs.lock().unwrap();
            Ok(RepoHead {
                source_rev: rev.clone(),
                documents: docs
                    .iter()
                    .map(|(path, content)| RepoDocument {
                        doc_path: path.clone(),
                        source_rev: rev.clone(),
                        content: content.clone(),
                    })
                    .collect(),
            })
        }
        async fn read(&self, doc_path: &str) -> SFResult<RepoDocument> {
            let docs = self.docs.lock().unwrap();
            let content = docs
                .get(doc_path)
                .ok_or_else(|| SFError::Validation(format!("missing {doc_path}")))?;
            Ok(RepoDocument {
                doc_path: doc_path.into(),
                source_rev: self.current_rev(),
                content: content.clone(),
            })
        }
        async fn commit(
            &self,
            doc_path: &str,
            expected_base_rev: &str,
            expected_base_sha256: &str,
            content: &str,
        ) -> SFResult<RepoCommitOutcome> {
            let current = self.read(doc_path).await?;
            if current.source_rev != expected_base_rev || current.sha256() != expected_base_sha256 {
                return Ok(RepoCommitOutcome::Conflict(current));
            }
            self.seed(doc_path, content);
            Ok(RepoCommitOutcome::Committed {
                commit: format!("commit-{}", self.current_rev()),
                source_rev: self.current_rev(),
                sha256: sha256_hex(content.as_bytes()),
            })
        }
    }

    #[derive(Default)]
    struct FakeWiki {
        docs: Mutex<HashMap<String, String>>,
    }

    #[async_trait]
    impl WikiBackend for FakeWiki {
        async fn health_check(&self) -> bool {
            true
        }
        fn provider_name(&self) -> &str {
            "fake"
        }
        async fn ingest_document(&self, relative_path: &str, content: &str) -> SFResult<()> {
            self.docs
                .lock()
                .unwrap()
                .insert(relative_path.to_string(), content.to_string());
            Ok(())
        }
        async fn read_document(&self, relative_path: &str) -> SFResult<WikiDocument> {
            let docs = self.docs.lock().unwrap();
            let content = docs
                .get(relative_path)
                .ok_or_else(|| SFError::Validation(format!("missing wiki doc {relative_path}")))?;
            Ok(WikiDocument {
                path: relative_path.into(),
                title: String::new(),
                content: content.clone(),
                tags: None,
                created_at: None,
                updated_at: None,
            })
        }
        async fn search(
            &self,
            _query: &str,
            _top_k: usize,
        ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
            Ok(Vec::new())
        }
        async fn search_with_tier(
            &self,
            _query: &str,
            _top_k: usize,
            _tier: SearchTier,
        ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn sha256_matches_the_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn sealed_envelope(key: &ed25519_dalek::SigningKey, payload: &[u8]) -> Vec<u8> {
        use base64::Engine as _;
        use ed25519_dalek::Signer;
        let sealed = cog_core::SealedBundle {
            alg: "ed25519".into(),
            key_id: "principle-key".into(),
            payload: base64::engine::general_purpose::STANDARD.encode(payload),
            signature: base64::engine::general_purpose::STANDARD
                .encode(key.sign(payload).to_bytes()),
        };
        serde_json::to_vec(&sealed).unwrap()
    }

    #[tokio::test]
    async fn a_principle_writeback_requires_a_verified_sealed_bundle() {
        use base64::Engine as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let key_b64 =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        let repo = FakeRepo::default();
        repo.seed("principles/no-hardcoding.md", "old principle");
        let wiki = FakeWiki::default();
        let engine = DocSyncEngine::new(&repo, &wiki);
        let base = repo.read("principles/no-hardcoding.md").await.unwrap();
        let new_body = "updated principle";
        let proposal = engine
            .propose_writeback(
                "principles/no-hardcoding.md",
                new_body,
                &base.source_rev,
                &base.sha256(),
                "wiki://proposal@principle",
                Some("owner"),
                None,
            )
            .unwrap();
        // Unsigned/garbage bytes cannot commit.
        let bad = engine
            .resolve_principle_writeback(&proposal, b"not a sealed bundle", &key_b64)
            .await
            .unwrap();
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].action, "conflict");
        assert_eq!(bad[0].reason.as_deref(), Some("unverified_bundle"));
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "old principle"
        );
        // A bundle signed by the wrong key is also refused.
        let other = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let wrong = engine
            .resolve_principle_writeback(
                &proposal,
                &sealed_envelope(&other, new_body.as_bytes()),
                &key_b64,
            )
            .await
            .unwrap();
        assert_eq!(wrong[0].reason.as_deref(), Some("unverified_bundle"));
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "old principle"
        );
        // A signed bundle carrying the proposed bytes commits and reprojects.
        let good = engine
            .resolve_principle_writeback(
                &proposal,
                &sealed_envelope(&key, new_body.as_bytes()),
                &key_b64,
            )
            .await
            .unwrap();
        assert_eq!(good.len(), 2);
        assert_eq!(good[0].action, "writeback_committed");
        assert_eq!(good[1].action, "projected");
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            new_body
        );
    }

    #[tokio::test]
    async fn projection_writes_the_exact_bytes_and_emits_a_verified_fact() {
        let repo = FakeRepo::default();
        repo.seed("internal-docs/design.md", "# Design\nbody\n");
        let wiki = FakeWiki::default();
        let engine = DocSyncEngine::new(&repo, &wiki);
        let facts = engine
            .project_snapshot(Some("doc-sync-worker"), None)
            .await
            .unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].action, "projected");
        assert_eq!(
            facts[0].sha256.as_deref(),
            Some(sha256_hex(b"# Design\nbody\n").as_str())
        );
        assert_eq!(
            facts[0].wiki_path.as_deref(),
            Some("design-docs/internal-docs/design.md")
        );
        assert_eq!(
            wiki.docs
                .lock()
                .unwrap()
                .get("design-docs/internal-docs/design.md")
                .map(String::as_str),
            Some("# Design\nbody\n")
        );
    }

    #[tokio::test]
    async fn advancing_a_document_preserves_the_prior_wiki_revision() {
        let repo = FakeRepo::default();
        repo.seed("internal-docs/design.md", "old body");
        let wiki = FakeWiki::default();
        let engine = DocSyncEngine::new(&repo, &wiki);
        engine.project_snapshot(Some("worker"), None).await.unwrap();
        repo.seed("internal-docs/design.md", "new body");
        engine.project_snapshot(Some("worker"), None).await.unwrap();
        let docs = wiki.docs.lock().unwrap();
        assert_eq!(
            docs.get("design-docs/internal-docs/design.md")
                .map(String::as_str),
            Some("new body")
        );
        let old_path = format!(
            "design-docs/.history/internal-docs/design.md.{}.md",
            sha256_hex(b"old body")
        );
        assert_eq!(docs.get(&old_path).map(String::as_str), Some("old body"));
    }

    #[tokio::test]
    async fn a_writeback_commits_then_reprojects_when_the_baseline_matches() {
        let repo = FakeRepo::default();
        repo.seed("internal-docs/design.md", "old");
        let wiki = FakeWiki::default();
        let engine = DocSyncEngine::new(&repo, &wiki);
        let base = repo.read("internal-docs/design.md").await.unwrap();
        let proposal = engine
            .propose_writeback(
                "internal-docs/design.md",
                "new body",
                &base.source_rev,
                &base.sha256(),
                "wiki://proposal@1",
                Some("employee:7"),
                Some("task-1"),
            )
            .unwrap();
        let facts = engine
            .resolve_writeback(&proposal, "new body")
            .await
            .unwrap();
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0].action, "writeback_committed");
        assert_eq!(
            facts[0].source_rev.as_deref(),
            Some(repo.current_rev().as_str())
        );
        assert!(facts[0].commit.is_some());
        assert_eq!(facts[1].action, "projected");
        assert_eq!(
            repo.read("internal-docs/design.md").await.unwrap().content,
            "new body"
        );
        assert_eq!(
            wiki.docs
                .lock()
                .unwrap()
                .get("design-docs/internal-docs/design.md")
                .map(String::as_str),
            Some("new body")
        );
    }

    #[tokio::test]
    async fn a_stale_baseline_emits_conflict_and_overwrites_nothing() {
        let repo = FakeRepo::default();
        repo.seed("internal-docs/design.md", "old");
        let wiki = FakeWiki::default();
        wiki.docs
            .lock()
            .unwrap()
            .insert("design-docs/internal-docs/design.md".into(), "old".into());
        let engine = DocSyncEngine::new(&repo, &wiki);
        let base = repo.read("internal-docs/design.md").await.unwrap();
        let proposal = engine
            .propose_writeback(
                "internal-docs/design.md",
                "editor version",
                &base.source_rev,
                &base.sha256(),
                "wiki://proposal@2",
                Some("employee:7"),
                None,
            )
            .unwrap();
        repo.seed("internal-docs/design.md", "repo moved");
        let facts = engine
            .resolve_writeback(&proposal, "editor version")
            .await
            .unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].action, "conflict");
        assert_eq!(facts[0].reason.as_deref(), Some("base_moved"));
        assert_eq!(
            repo.read("internal-docs/design.md").await.unwrap().content,
            "repo moved"
        );
        assert_eq!(
            wiki.docs
                .lock()
                .unwrap()
                .get("design-docs/internal-docs/design.md")
                .map(String::as_str),
            Some("old")
        );
    }

    #[tokio::test]
    async fn a_content_hash_mismatch_is_a_conflict_not_a_commit() {
        let repo = FakeRepo::default();
        repo.seed("internal-docs/design.md", "old");
        let wiki = FakeWiki::default();
        let engine = DocSyncEngine::new(&repo, &wiki);
        let base = repo.read("internal-docs/design.md").await.unwrap();
        let proposal = engine
            .propose_writeback(
                "internal-docs/design.md",
                "intended",
                &base.source_rev,
                &base.sha256(),
                "wiki://proposal@3",
                None,
                None,
            )
            .unwrap();
        let facts = engine
            .resolve_writeback(&proposal, "tampered")
            .await
            .unwrap();
        assert_eq!(facts[0].action, "conflict");
        assert_eq!(facts[0].reason.as_deref(), Some("sha_mismatch"));
        assert_eq!(
            repo.read("internal-docs/design.md").await.unwrap().content,
            "old"
        );
    }
}
