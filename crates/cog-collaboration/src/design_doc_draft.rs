//! Planner design-document drafts: submit the proposal and hold the task
//! until the host writer commits and projects the draft.

use std::sync::Arc;

use cog_core::contract::event_doc_sync::{DesignDocWriteback, DocSyncFact};
use cog_core::{DesignDocRef, ObjectBackend, SFError, SFResult, StateBackend, Task};

use crate::squad::pge::types::DesignDocDraft;

pub(crate) const WAIT_REASON: &str = "awaiting_design_doc_projection";

/// Submit one planner draft as a design-document writeback proposal.
pub(crate) async fn submit_proposal(
    objects: &Arc<dyn ObjectBackend>,
    service: &Arc<dyn DesignDocWriteback>,
    task_id: &str,
    agent: &str,
    draft: &DesignDocDraft,
) -> SFResult<DocSyncFact> {
    let doc_path = draft.doc_path.trim();
    if doc_path.starts_with("principles/") {
        return Err(SFError::Validation(format!(
            "planner design doc draft {doc_path:?} must use the sealed-bundle principle path"
        )));
    }
    if !(doc_path.starts_with("internal-docs/") || doc_path.starts_with("specs/")) {
        return Err(SFError::Validation(format!(
            "planner design doc draft {doc_path:?} is outside internal-docs/ and specs/"
        )));
    }
    let content = draft.content.trim();
    if content.is_empty() {
        return Err(SFError::Validation(format!(
            "planner design doc draft {doc_path:?} has no content"
        )));
    }
    let digest = cog_core::contract::dataset::sha256_of(content.as_bytes());
    let object_ref = format!("doc-sync/{digest}");
    objects.put(&object_ref, content.as_bytes()).await?;
    let base_rev = if draft.base_rev.trim().is_empty() {
        "absent"
    } else {
        draft.base_rev.trim()
    };
    let empty_sha = cog_core::contract::dataset::sha256_of(b"");
    let base_sha = if draft.base_sha256.trim().is_empty() {
        empty_sha.as_str()
    } else {
        draft.base_sha256.trim()
    };
    let facts = service
        .submit_design_writeback(
            doc_path,
            content,
            base_rev,
            base_sha,
            &object_ref,
            Some(agent),
            Some(task_id),
        )
        .await?;
    facts
        .iter()
        .find(|fact| matches!(fact.action.as_str(), "writeback_proposed" | "projected"))
        .cloned()
        .ok_or_else(|| {
            SFError::Validation(format!(
                "writeback for {doc_path} returned neither writeback_proposed nor projected"
            ))
        })
}

/// The author of a planner draft: the task claimant if named, otherwise the
/// planner role itself.
pub(crate) fn writeback_agent(task: &Task) -> String {
    task.claimed_by()
        .or_else(|| task.input.get("agent_id").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(cog_core::roles::PLANNER)
        .to_string()
}

/// Holds one running task while its planner draft is written back and
/// projected. The task row carries the wait identity so the release path can
/// bind the verified reference and clear the wait.
#[derive(Clone)]
pub(crate) struct AtomicDesignDocDraftHandler {
    objects: Arc<dyn ObjectBackend>,
    service: Arc<dyn DesignDocWriteback>,
    state_backend: Arc<dyn StateBackend>,
    workspace_id: String,
    task_id: String,
    agent: String,
}

impl AtomicDesignDocDraftHandler {
    pub(crate) fn for_task(
        objects: Arc<dyn ObjectBackend>,
        service: Arc<dyn DesignDocWriteback>,
        state_backend: Arc<dyn StateBackend>,
        workspace_id: String,
        task: &Task,
    ) -> Self {
        Self {
            objects,
            service,
            state_backend,
            workspace_id,
            task_id: task.id.clone(),
            agent: writeback_agent(task),
        }
    }
}

#[async_trait::async_trait]
impl crate::squad::pge::pipeline::DesignDocDraftHandler for AtomicDesignDocDraftHandler {
    async fn handle(&self, draft: &DesignDocDraft) -> SFResult<bool> {
        let Some(mut task) = self
            .state_backend
            .dag_get_task(&self.workspace_id, &self.task_id)
            .await?
        else {
            return Err(SFError::TaskFailed {
                task_id: self.task_id.clone(),
                reason: "Task not found".into(),
            });
        };
        let doc_path = draft.doc_path.trim();
        if task
            .design_docs
            .iter()
            .any(|doc: &DesignDocRef| doc.doc_path == doc_path)
        {
            return Ok(false);
        }
        let fact = submit_proposal(
            &self.objects,
            &self.service,
            &self.task_id,
            &self.agent,
            draft,
        )
        .await?;
        if fact.action == "projected" {
            let reference = DesignDocRef {
                doc_path: fact.doc_path.clone(),
                source_rev: fact.source_rev.clone().unwrap_or_default(),
                sha256: fact.sha256.clone().unwrap_or_default(),
            };
            if !reference.source_rev.is_empty()
                && reference.sha256.len() == 64
                && !task.design_docs.contains(&reference)
            {
                task.design_docs.push(reference);
            }
            self.state_backend
                .dag_set_task(&self.workspace_id, &self.task_id, &task)
                .await?;
            return Ok(true);
        }
        if !task.input.is_object() {
            task.input = serde_json::json!({});
        }
        if let Some(object) = task.input.as_object_mut() {
            object.insert("wait_reason".into(), serde_json::json!(WAIT_REASON));
            object.insert(
                "wait_proposal".into(),
                serde_json::json!({
                    "doc_path": fact.doc_path,
                    "proposed_sha256": fact.proposed_sha256,
                }),
            );
            object.insert(
                "wait_started_at".into(),
                serde_json::json!(chrono::Utc::now().to_rfc3339()),
            );
        }
        self.state_backend
            .dag_set_task(&self.workspace_id, &self.task_id, &task)
            .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::contract::event_doc_sync::DocSyncFact;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Objects(Mutex<std::collections::HashMap<String, Vec<u8>>>);

    #[async_trait::async_trait]
    impl ObjectBackend for Objects {
        async fn put(&self, key: &str, data: &[u8]) -> SFResult<String> {
            self.0
                .lock()
                .unwrap()
                .insert(key.to_string(), data.to_vec());
            Ok(format!("memory://{key}"))
        }
        async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        async fn delete(&self, key: &str) -> SFResult<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        async fn presign_url(&self, _key: &str, _expiry: u64) -> SFResult<String> {
            Ok(String::new())
        }
        async fn exists(&self, key: &str) -> SFResult<bool> {
            Ok(self.0.lock().unwrap().contains_key(key))
        }
        async fn list(&self, _prefix: Option<&str>) -> SFResult<Vec<String>> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
    }

    #[derive(Default)]
    struct Proposals(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl DesignDocWriteback for Proposals {
        async fn submit_design_writeback(
            &self,
            doc_path: &str,
            content: &str,
            base_rev: &str,
            base_sha256: &str,
            object_ref: &str,
            _agent_id: Option<&str>,
            task_id: Option<&str>,
        ) -> SFResult<Vec<DocSyncFact>> {
            self.0.lock().unwrap().push(doc_path.to_string());
            Ok(vec![DocSyncFact {
                action: "writeback_proposed".into(),
                doc_path: doc_path.to_string(),
                source_rev: None,
                sha256: None,
                base_rev: Some(base_rev.to_string()),
                base_sha256: Some(base_sha256.to_string()),
                proposed_sha256: Some(cog_core::contract::dataset::sha256_of(content.as_bytes())),
                object_ref: Some(object_ref.to_string()),
                commit: None,
                wiki_path: None,
                reason: None,
                task_id: task_id.map(str::to_string),
                agent_id: Some("planner".into()),
            }])
        }
    }

    #[tokio::test]
    async fn an_atomic_draft_holds_its_task_until_the_reference_is_bound() {
        let objects = Arc::new(Objects::default());
        let service = Arc::new(Proposals::default());
        let backend = Arc::new(cog_test_support::MemoryStateBackend::new());
        let mut task = Task::new(
            "root-draft",
            cog_core::TaskType::Custom("ralph_pipeline_goal".into()),
            serde_json::json!({"goal": "write the terminal doc"}),
        );
        task.terminal = "the document is committed and projected".into();
        backend
            .dag_set_task("ws", "root-draft", &task)
            .await
            .unwrap();
        let handler = AtomicDesignDocDraftHandler::for_task(
            objects.clone(),
            service.clone(),
            backend.clone(),
            "ws".into(),
            &task,
        );
        let draft = DesignDocDraft {
            doc_path: "internal-docs/2026-12-24_draft.md".into(),
            content: "# Terminal\n\nthe document is committed and projected".into(),
            base_rev: String::new(),
            base_sha256: String::new(),
        };
        use crate::squad::pge::pipeline::DesignDocDraftHandler as _;
        assert!(handler.handle(&draft).await.unwrap());
        let stored = backend
            .dag_get_task("ws", "root-draft")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.input["wait_reason"], WAIT_REASON);
        assert_eq!(
            stored.input["wait_proposal"]["doc_path"],
            "internal-docs/2026-12-24_draft.md"
        );
        assert_eq!(service.0.lock().unwrap().len(), 1);

        let mut bound = stored;
        bound.design_docs.push(DesignDocRef {
            doc_path: draft.doc_path.clone(),
            source_rev: "rev-1".into(),
            sha256: "a".repeat(64),
        });
        backend
            .dag_set_task("ws", "root-draft", &bound)
            .await
            .unwrap();
        assert!(
            !handler.handle(&draft).await.unwrap(),
            "a task already carrying the projected reference continues to generation"
        );
        assert_eq!(service.0.lock().unwrap().len(), 1);
    }
}
