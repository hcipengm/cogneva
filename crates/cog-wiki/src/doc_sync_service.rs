//! Runtime-side writeback proposal intake for the host-driven projection model.
//!
//! The private repository lives where the host projector can read it; the
//! runtime holds no repository path or credentials. A wiki edit therefore
//! enters the event stream as a pending `writeback_proposed` fact. The host
//! projector commits the matching bytes to the private repository and the next
//! `cogneva wiki project-bundle` records `writeback_committed`.

use std::sync::Arc;

use async_trait::async_trait;

use cog_core::contract::event_doc_sync::{DocSyncFact, DocSyncService};
use cog_core::contract::event_fact::{EventPayload, EventStore, FactEvent};
use cog_core::{SFError, SFResult};

pub use cog_core::contract::event_doc_sync::{
    record_rejection, rejection_readings, DOC_WRITEBACK_REJECTED_TOTAL, REJECTION_REASONS,
};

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

    /// 设计文档回写只允许私有文档仓的登记根：根外路径无权回写。
    fn require_doc_root(doc_path: &str) -> SFResult<()> {
        if doc_path.starts_with("internal-docs/")
            || doc_path.starts_with("specs/")
            || doc_path.starts_with("principles/")
        {
            return Ok(());
        }
        Err(SFError::Validation(format!(
            "design writeback path {doc_path:?} is outside the registered document roots"
        )))
    }

    /// 回写提案必须带已认证的非空 `agent_id`：无身份/空白的提案不落盘，
    /// 否则后续授权与计数都无从谈起。
    fn require_agent_id(agent_id: Option<&str>) -> SFResult<&str> {
        agent_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                SFError::Validation(
                    "a design writeback proposal needs an authenticated agent_id".into(),
                )
            })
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
            record_rejection("path");
            return Err(SFError::Validation(format!(
                "principle document {doc_path} must go through the sealed-bundle writeback path"
            )));
        }
        if let Err(error) = Self::require_doc_root(doc_path) {
            record_rejection("path");
            return Err(error);
        }
        let agent_id = match Self::require_agent_id(agent_id) {
            Ok(agent_id) => agent_id,
            Err(error) => {
                record_rejection("identity");
                return Err(error);
            }
        };
        if content.trim().is_empty() {
            record_rejection("blank");
            return Err(SFError::Validation(
                "a design writeback proposal needs non-blank content".into(),
            ));
        }
        let proposal = crate::doc_sync::propose_writeback(
            doc_path,
            content,
            base_rev,
            base_sha256,
            object_ref,
            Some(agent_id),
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
            record_rejection("path");
            return Err(SFError::Validation(format!(
                "sealed-bundle writeback only applies to principles/, got {doc_path}"
            )));
        }
        if let Err(error) = Self::require_doc_root(doc_path) {
            record_rejection("path");
            return Err(error);
        }
        let agent_id = match Self::require_agent_id(agent_id) {
            Ok(agent_id) => agent_id,
            Err(error) => {
                record_rejection("identity");
                return Err(error);
            }
        };
        let key = self.principle_verify_key_b64.as_deref().unwrap_or_default();
        if let Some(expected) = self.principle_key_id.as_deref() {
            let sealed: cog_core::SealedBundle =
                serde_json::from_slice(sealed_envelope).map_err(|e| {
                    record_rejection("sealed");
                    SFError::Validation(format!("sealed bundle is not JSON: {e}"))
                })?;
            if sealed.key_id != expected {
                record_rejection("sealed");
                return Err(SFError::Validation(format!(
                    "sealed bundle key_id {:?} does not match expected {expected:?}",
                    sealed.key_id
                )));
            }
        }
        let payload = cog_core::open_sealed(sealed_envelope, key).map_err(|e| {
            record_rejection("sealed");
            SFError::Validation(format!("sealed principle writeback refused: {e}"))
        })?;
        let content = String::from_utf8(payload).map_err(|e| {
            record_rejection("sealed");
            SFError::Validation(format!("sealed bundle payload is not UTF-8: {e}"))
        })?;
        if content.trim().is_empty() {
            record_rejection("blank");
            return Err(SFError::Validation(
                "a principle writeback proposal needs non-blank content".into(),
            ));
        }
        let proposal = crate::doc_sync::propose_writeback(
            doc_path,
            &content,
            base_rev,
            base_sha256,
            object_ref,
            Some(agent_id),
            task_id,
        )?;
        self.record(vec![proposal]).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_sync::sha256_hex;
    use std::sync::Mutex;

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
    async fn a_design_writeback_outside_registered_roots_is_refused() {
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events.clone());
        let error = service
            .submit_design_writeback(
                "src/main.rs",
                "new body",
                "rev1",
                &sha256_hex(b"old body"),
                "doc-sync/proposal",
                Some("editor"),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("registered document roots"), "{error}");
        assert!(events.events.lock().unwrap().is_empty());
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
    async fn a_writeback_proposal_without_an_authenticated_agent_is_refused() {
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events.clone());
        for agent in [None, Some(""), Some("   ")] {
            let error = service
                .submit_design_writeback(
                    "internal-docs/design.md",
                    "new body",
                    "rev1",
                    &sha256_hex(b"old body"),
                    "doc-sync/proposal",
                    agent,
                    None,
                )
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains("authenticated agent_id"), "{error}");
        }
        assert!(events.events.lock().unwrap().is_empty());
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
    async fn pending_service_records_a_verified_principle_proposal() {
        use base64::Engine as _;
        let key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let key_b64 =
            base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events)
            .with_principle_key(key_b64)
            .with_principle_key_id("principle-key");
        let chain = service
            .submit_principle_writeback(
                "principles/no-hardcoding.md",
                &sealed_envelope(&key, b"new principle", "principle-key"),
                "rev1",
                &sha256_hex(b"old principle"),
                "doc-sync/sealed",
                Some("editor"),
                None,
            )
            .await
            .unwrap();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].action, "writeback_proposed");
        assert_eq!(chain[0].proposed_sha256, Some(sha256_hex(b"new principle")));
    }

    #[tokio::test]
    async fn a_blank_design_writeback_is_refused_and_counted() {
        let events = Arc::new(RecordingEvents {
            events: Mutex::new(Vec::new()),
        });
        let service = PendingDocSyncService::new(events.clone());
        let before = super::rejection_readings()
            .iter()
            .find(|m| m.labels.get("reason").map(String::as_str) == Some("blank"))
            .map(|m| m.value)
            .unwrap_or(0.0);
        let error = service
            .submit_design_writeback(
                "internal-docs/design.md",
                "   ",
                "rev1",
                &sha256_hex(b"old body"),
                "doc-sync/proposal",
                Some("editor"),
                None,
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("non-blank"), "{error}");
        assert!(events.events.lock().unwrap().is_empty());
        let after = super::rejection_readings()
            .iter()
            .find(|m| m.labels.get("reason").map(String::as_str) == Some("blank"))
            .map(|m| m.value)
            .unwrap_or(0.0);
        assert!(after > before, "the refusal has to be counted");
    }
}
