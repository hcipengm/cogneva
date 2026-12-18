//! Production coordinator that executes the document-sync protocol and
//! records every fact in the event stream.

use std::sync::Arc;

use async_trait::async_trait;
use cog_core::contract::event_doc_sync::{DocSyncFact, DocSyncService};
use cog_core::contract::event_fact::{EventPayload, EventStore, FactEvent};
use cog_core::{SFError, SFResult, WikiBackend};

use crate::doc_sync::{is_sha256_hex, DocSyncEngine, DocumentRepository};

pub struct WikiDocSyncService {
    repository: Arc<dyn DocumentRepository>,
    wiki: Arc<dyn WikiBackend>,
    events: Arc<dyn EventStore>,
    principle_verify_key_b64: Option<String>,
    principle_key_id: Option<String>,
}

impl WikiDocSyncService {
    pub fn new(
        repository: Arc<dyn DocumentRepository>,
        wiki: Arc<dyn WikiBackend>,
        events: Arc<dyn EventStore>,
    ) -> Self {
        Self {
            repository,
            wiki,
            events,
            principle_verify_key_b64: None,
            principle_key_id: None,
        }
    }

    pub fn with_principle_key(mut self, key_b64: impl Into<String>) -> Self {
        self.principle_verify_key_b64 = Some(key_b64.into());
        self
    }

    pub fn with_principle_key_id(mut self, key_id: impl Into<String>) -> Self {
        self.principle_key_id = Some(key_id.into());
        self
    }

    fn engine(&self) -> DocSyncEngine<'_> {
        DocSyncEngine::new(self.repository.as_ref(), self.wiki.as_ref())
    }

    fn validate_fact(&self, fact: &DocSyncFact) -> SFResult<()> {
        if !fact.is_known_action() {
            return Err(SFError::Validation(format!(
                "doc_sync action {:?} is outside the closed set",
                fact.action
            )));
        }
        crate::doc_sync::safe_doc_path(&fact.doc_path)?;
        for (field, value) in [
            ("sha256", fact.sha256.as_deref()),
            ("base_sha256", fact.base_sha256.as_deref()),
            ("proposed_sha256", fact.proposed_sha256.as_deref()),
        ] {
            if let Some(value) = value {
                if !is_sha256_hex(value) {
                    return Err(SFError::Validation(format!(
                        "doc_sync.{field} must be 64 lowercase hex characters"
                    )));
                }
            }
        }
        let require = |value: &Option<String>, name: &str| -> SFResult<()> {
            value
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|_| ())
                .ok_or_else(|| SFError::Validation(format!("doc_sync.{name} is required")))
        };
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
                require(&fact.reason, "reason")?;
                let reason = fact.reason.as_deref().unwrap_or_default();
                if !cog_core::contract::event_doc_sync::DOC_SYNC_CONFLICT_REASONS.contains(&reason)
                {
                    return Err(SFError::Validation(format!(
                        "doc_sync.reason {reason:?} is outside the closed set"
                    )));
                }
            }
            _ => unreachable!("action membership was checked above"),
        }
        Ok(())
    }

    async fn record(&self, facts: Vec<DocSyncFact>) -> SFResult<Vec<DocSyncFact>> {
        for fact in &facts {
            self.validate_fact(fact)?;
            let event_id = self.events.next_event_id();
            let mut event = FactEvent::new(EventPayload::DocSync(fact.clone()));
            event.event_id = Some(event_id);
            self.events.append(event).await?;
        }
        Ok(facts)
    }
}

#[async_trait]
impl DocSyncService for WikiDocSyncService {
    async fn project_snapshot(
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
        let engine = self.engine();
        let mut facts = Vec::with_capacity(head.documents.len());
        let mut failed = 0usize;
        for doc in &head.documents {
            let mut doc = doc.clone();
            if doc.source_rev.trim().is_empty() {
                doc.source_rev = head.source_rev.clone();
            }
            match engine.write_wiki_and_verify(&doc, agent_id, task_id).await {
                Ok(fact) => {
                    self.record(vec![fact.clone()]).await?;
                    facts.push(fact);
                }
                Err(error) => {
                    failed += 1;
                    tracing::warn!(
                        doc_path = %doc.doc_path,
                        error = %error,
                        "design-document projection failed; the previous projection stays readable"
                    );
                }
            }
        }
        if failed > 0 && facts.is_empty() {
            return Err(SFError::Validation(format!(
                "no design document could be projected ({failed} failed)"
            )));
        }
        Ok(facts)
    }

    async fn submit_design_writeback(
        &self,
        doc_path: &str,
        content: &str,
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        if doc_path.starts_with("principles/") {
            return Err(SFError::Validation(format!(
                "principle document {doc_path} must go through the sealed-bundle writeback path"
            )));
        }
        let engine = self.engine();
        let proposal = engine.propose_writeback(
            doc_path,
            content,
            base_rev,
            base_sha256,
            object_ref,
            agent_id,
            task_id,
        )?;
        self.record(vec![proposal.clone()]).await?;
        let resolution = engine.resolve_writeback(&proposal, content).await?;
        let mut chain = vec![proposal];
        chain.extend(resolution.clone());
        self.record(resolution).await?;
        Ok(chain)
    }

    async fn submit_principle_writeback(
        &self,
        doc_path: &str,
        sealed_envelope: &[u8],
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        if !doc_path.starts_with("principles/") {
            return Err(SFError::Validation(format!(
                "sealed-bundle writeback only applies to principles/, got {doc_path}"
            )));
        }
        let engine = self.engine();
        let key = self.principle_verify_key_b64.as_deref().unwrap_or_default();
        let key_id_mismatch = self.principle_key_id.as_deref().is_some_and(|expected| {
            serde_json::from_slice::<cog_core::SealedBundle>(sealed_envelope)
                .map(|sealed| sealed.key_id != expected)
                .unwrap_or(true)
        });
        // The proposal must be recorded before resolution, including when the
        // sealed bundle fails verification: an unsigned edit is still a fact.
        let proposal_content = if key_id_mismatch {
            String::from_utf8_lossy(sealed_envelope).into_owned()
        } else {
            match cog_core::open_sealed(sealed_envelope, key) {
                Ok(payload) => String::from_utf8(payload).map_err(|e| {
                    SFError::Validation(format!("sealed bundle payload is not UTF-8: {e}"))
                })?,
                Err(_) => String::from_utf8_lossy(sealed_envelope).into_owned(),
            }
        };
        let proposal = engine.propose_writeback(
            doc_path,
            &proposal_content,
            base_rev,
            base_sha256,
            object_ref,
            agent_id,
            task_id,
        )?;
        self.record(vec![proposal.clone()]).await?;
        let resolution = if key_id_mismatch {
            engine
                .resolve_principle_writeback(&proposal, sealed_envelope, "")
                .await?
        } else {
            engine
                .resolve_principle_writeback(&proposal, sealed_envelope, key)
                .await?
        };
        let mut chain = vec![proposal];
        chain.extend(resolution.clone());
        self.record(resolution).await?;
        Ok(chain)
    }
}

/// Runtime-side service for the host-driven projection model.
///
/// The private repository lives where the host projector can read it; the
/// runtime holds no repository path or credentials. Writeback edits therefore
/// enter the stream as pending `writeback_proposed` facts; the host projector
/// commits them to the private repository and the next `wiki project-bundle`
/// records `writeback_committed` when it projects the matching bytes.
pub struct PendingDocSyncService {
    events: Arc<dyn EventStore>,
    principle_verify_key_b64: Option<String>,
    principle_key_id: Option<String>,
}

impl PendingDocSyncService {
    pub fn new(events: Arc<dyn EventStore>) -> Self {
        Self {
            events,
            principle_verify_key_b64: None,
            principle_key_id: None,
        }
    }

    pub fn with_principle_key(mut self, key_b64: impl Into<String>) -> Self {
        self.principle_verify_key_b64 = Some(key_b64.into());
        self
    }

    pub fn with_principle_key_id(mut self, key_id: impl Into<String>) -> Self {
        self.principle_key_id = Some(key_id.into());
        self
    }

    async fn record(&self, facts: Vec<DocSyncFact>) -> SFResult<Vec<DocSyncFact>> {
        for fact in &facts {
            let event_id = self.events.next_event_id();
            let mut event = FactEvent::new(EventPayload::DocSync(fact.clone()));
            event.event_id = Some(event_id);
            self.events.append(event).await?;
        }
        Ok(facts)
    }
}

#[async_trait]
impl DocSyncService for PendingDocSyncService {
    async fn project_snapshot(
        &self,
        _agent_id: Option<&str>,
        _task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        Err(SFError::Config(
            "design-document projection is driven by the host-side bundle projector \
             (`cogneva wiki project-bundle`); no repository is mounted in the runtime"
                .into(),
        ))
    }

    async fn submit_design_writeback(
        &self,
        doc_path: &str,
        content: &str,
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        if doc_path.starts_with("principles/") {
            return Err(SFError::Validation(format!(
                "principle document {doc_path} must go through the sealed-bundle writeback path"
            )));
        }
        let proposal = crate::doc_sync::propose_writeback(
            doc_path,
            content,
            base_rev,
            base_sha256,
            object_ref,
            agent_id,
            task_id,
        )?;
        self.record(vec![proposal]).await
    }

    async fn submit_principle_writeback(
        &self,
        doc_path: &str,
        sealed_envelope: &[u8],
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        if !doc_path.starts_with("principles/") {
            return Err(SFError::Validation(format!(
                "sealed-bundle writeback only applies to principles/, got {doc_path}"
            )));
        }
        let key = self.principle_verify_key_b64.as_deref().unwrap_or_default();
        if let Some(expected) = self.principle_key_id.as_deref() {
            let sealed: cog_core::SealedBundle = serde_json::from_slice(sealed_envelope)
                .map_err(|e| SFError::Validation(format!("sealed bundle is not JSON: {e}")))?;
            if sealed.key_id != expected {
                return Err(SFError::Validation(format!(
                    "sealed bundle key_id {:?} does not match expected {expected:?}",
                    sealed.key_id
                )));
            }
        }
        let payload = cog_core::open_sealed(sealed_envelope, key)
            .map_err(|e| SFError::Validation(format!("sealed principle writeback refused: {e}")))?;
        let content = String::from_utf8(payload)
            .map_err(|e| SFError::Validation(format!("sealed bundle payload is not UTF-8: {e}")))?;
        let proposal = crate::doc_sync::propose_writeback(
            doc_path,
            &content,
            base_rev,
            base_sha256,
            object_ref,
            agent_id,
            task_id,
        )?;
        self.record(vec![proposal]).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_sync::{sha256_hex, RepoCommitOutcome, RepoDocument, RepoHead};
    use cog_core::{EventStore, SFResult};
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
    }
    #[async_trait]
    impl DocumentRepository for FakeRepo {
        async fn snapshot(&self) -> SFResult<RepoHead> {
            let rev = format!("rev{}", *self.rev.lock().unwrap());
            Ok(RepoHead {
                source_rev: rev.clone(),
                documents: self
                    .docs
                    .lock()
                    .unwrap()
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
                .cloned()
                .ok_or_else(|| SFError::Validation(format!("missing {doc_path}")))?;
            Ok(RepoDocument {
                doc_path: doc_path.to_string(),
                source_rev: format!("rev{}", *self.rev.lock().unwrap()),
                content,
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
            if current.source_rev != expected_base_rev
                || sha256_hex(current.content.as_bytes()) != expected_base_sha256
            {
                return Ok(RepoCommitOutcome::Conflict(current));
            }
            self.docs
                .lock()
                .unwrap()
                .insert(doc_path.to_string(), content.to_string());
            *self.rev.lock().unwrap() += 1;
            let rev = format!("rev{}", *self.rev.lock().unwrap());
            Ok(RepoCommitOutcome::Committed {
                commit: format!("commit-{rev}"),
                source_rev: rev,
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
        async fn ingest_document(&self, path: &str, content: &str) -> SFResult<()> {
            self.docs
                .lock()
                .unwrap()
                .insert(path.into(), content.into());
            Ok(())
        }
        async fn read_document(&self, path: &str) -> SFResult<cog_core::WikiDocument> {
            let content = self
                .docs
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| SFError::Validation(format!("missing {path}")))?;
            Ok(cog_core::WikiDocument {
                path: path.into(),
                title: "doc".into(),
                content,
                tags: None,
                created_at: None,
                updated_at: None,
            })
        }
        async fn list_documents(&self) -> SFResult<Vec<cog_core::WikiDocument>> {
            Ok(Vec::new())
        }
        async fn search(
            &self,
            _query: &str,
            _top_k: usize,
        ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
            Ok(Vec::new())
        }
        async fn delete_document(&self, _path: &str) -> SFResult<()> {
            Ok(())
        }
    }

    struct RecordingEvents {
        events: Mutex<Vec<FactEvent>>,
    }
    #[async_trait]
    impl EventStore for RecordingEvents {
        fn writer(&self) -> &str {
            "doc-sync-test"
        }
        fn next_event_id(&self) -> String {
            format!("e-{}", self.events.lock().unwrap().len() + 1)
        }
        async fn append(&self, event: FactEvent) -> SFResult<()> {
            self.events.lock().unwrap().push(event);
            Ok(())
        }
    }

    #[tokio::test]
    async fn sync_service_records_projection_and_conflicts_as_events() {
        let repo = Arc::new(FakeRepo::default());
        repo.seed("internal-docs/design.md", "old body");
        let wiki = Arc::new(FakeWiki::default());
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = WikiDocSyncService::new(repo.clone(), wiki.clone(), events.clone());

        let projected = service.project_snapshot(Some("sync"), None).await.unwrap();
        assert_eq!(projected[0].action, "projected");
        assert_eq!(
            wiki.read_document("design-docs/internal-docs/design.md")
                .await
                .unwrap()
                .content,
            "old body"
        );

        let current = repo.read("internal-docs/design.md").await.unwrap();
        let chain = service
            .submit_design_writeback(
                "internal-docs/design.md",
                "new body",
                &current.source_rev,
                &sha256_hex(current.content.as_bytes()),
                "doc-sync/proposal",
                Some("editor"),
                Some("task-1"),
            )
            .await
            .unwrap();
        let actions: Vec<&str> = chain.iter().map(|f| f.action.as_str()).collect();
        assert_eq!(
            actions,
            vec!["writeback_proposed", "writeback_committed", "projected"]
        );
        assert_eq!(
            wiki.read_document("design-docs/internal-docs/design.md")
                .await
                .unwrap()
                .content,
            "new body"
        );

        // Two events for the proposal+resolution chain plus the initial projection.
        assert_eq!(events.events.lock().unwrap().len(), 4);

        // A stale baseline becomes a conflict event and leaves the wiki body alone.
        let stale = service
            .submit_design_writeback(
                "internal-docs/design.md",
                "stale body",
                &current.source_rev,
                &sha256_hex(current.content.as_bytes()),
                "doc-sync/stale",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        assert!(stale.iter().any(|f| f.action == "conflict"));
        assert_eq!(
            wiki.read_document("design-docs/internal-docs/design.md")
                .await
                .unwrap()
                .content,
            "new body"
        );
    }

    fn sealed_envelope(key: &ed25519_dalek::SigningKey, payload: &[u8], key_id: &str) -> Vec<u8> {
        use base64::Engine as _;
        use ed25519_dalek::Signer;
        let sealed = cog_core::SealedBundle {
            alg: "ed25519".into(),
            key_id: key_id.into(),
            payload: base64::engine::general_purpose::STANDARD.encode(payload),
            signature: base64::engine::general_purpose::STANDARD
                .encode(key.sign(payload).to_bytes()),
        };
        serde_json::to_vec(&sealed).unwrap()
    }

    #[tokio::test]
    async fn a_mismatched_principle_key_id_stays_a_conflict() {
        use base64::Engine as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[11u8; 32]);
        let key_b64 =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        let repo = Arc::new(FakeRepo::default());
        repo.seed("principles/no-hardcoding.md", "old principle");
        let wiki = Arc::new(FakeWiki::default());
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = WikiDocSyncService::new(repo.clone(), wiki.clone(), events)
            .with_principle_key(key_b64)
            .with_principle_key_id("other-key");
        let base = repo.read("principles/no-hardcoding.md").await.unwrap();
        let chain = service
            .submit_principle_writeback(
                "principles/no-hardcoding.md",
                &sealed_envelope(&key, b"new principle", "principle-key"),
                &base.source_rev,
                &sha256_hex(base.content.as_bytes()),
                "doc-sync/sealed",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        let actions: Vec<&str> = chain.iter().map(|f| f.action.as_str()).collect();
        assert_eq!(actions, vec!["writeback_proposed", "conflict"]);
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "old principle"
        );
    }

    #[tokio::test]
    async fn a_signed_principle_writeback_commits_and_reprojects() {
        use base64::Engine as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let key_b64 =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        let repo = Arc::new(FakeRepo::default());
        repo.seed("principles/no-hardcoding.md", "old principle");
        let wiki = Arc::new(FakeWiki::default());
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service =
            WikiDocSyncService::new(repo.clone(), wiki.clone(), events).with_principle_key(key_b64);
        let base = repo.read("principles/no-hardcoding.md").await.unwrap();
        let chain = service
            .submit_principle_writeback(
                "principles/no-hardcoding.md",
                &sealed_envelope(&key, b"new principle", "principle-key"),
                &base.source_rev,
                &sha256_hex(base.content.as_bytes()),
                "doc-sync/sealed",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        let actions: Vec<&str> = chain.iter().map(|f| f.action.as_str()).collect();
        assert_eq!(
            actions,
            vec!["writeback_proposed", "writeback_committed", "projected"]
        );
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "new principle"
        );
        assert_eq!(
            wiki.read_document("design-docs/principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "new principle"
        );
    }

    #[tokio::test]
    async fn pending_service_records_a_proposal_without_any_repository() {
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events.clone());
        let chain = service
            .submit_design_writeback(
                "internal-docs/design.md",
                "new body",
                "rev1",
                &sha256_hex(b"old body"),
                "doc-sync/proposal",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].action, "writeback_proposed");
        assert_eq!(events.events.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn pending_service_refuses_an_unverified_principle_bundle() {
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events);
        let error = service
            .submit_principle_writeback(
                "principles/no-hardcoding.md",
                b"not a sealed bundle",
                "rev1",
                &sha256_hex(b"old principle"),
                "doc-sync/sealed",
                Some("editor"),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("sealed principle writeback refused"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn an_unsigned_principle_writeback_is_only_a_proposal_and_conflict() {
        let repo = Arc::new(FakeRepo::default());
        repo.seed("principles/no-hardcoding.md", "old principle");
        let wiki = Arc::new(FakeWiki::default());
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = WikiDocSyncService::new(repo.clone(), wiki.clone(), events.clone());
        let base = repo.read("principles/no-hardcoding.md").await.unwrap();
        let chain = service
            .submit_principle_writeback(
                "principles/no-hardcoding.md",
                b"not a sealed bundle",
                &base.source_rev,
                &sha256_hex(base.content.as_bytes()),
                "doc-sync/sealed",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        let actions: Vec<&str> = chain.iter().map(|f| f.action.as_str()).collect();
        assert_eq!(actions, vec!["writeback_proposed", "conflict"]);
        assert_eq!(
            repo.read("principles/no-hardcoding.md")
                .await
                .unwrap()
                .content,
            "old principle"
        );
    }
}
