//! Design-document projection facts and the writeback proposal shape.
//!
//! The private repository is the source of truth and lives where the host-side
//! projector can read it. The runtime only receives a self-verifying bundle,
//! writes each document under `design-docs/<doc_path>`, reads the bytes back to
//! check the sha256, and emits a `projected` fact with metadata only (never the
//! document body). A wiki edit enters the stream as a `writeback_proposed`
//! fact; the host projector commits it to the private repository and the next
//! projection records `writeback_committed`.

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

/// One document read from the private repository at a revision.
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
/// fact. Shared by the host-driven bundle projector.
pub async fn project_document(
    wiki: &dyn WikiBackend,
    doc: &RepoDocument,
    agent_id: Option<&str>,
    task_id: Option<&str>,
) -> SFResult<DocSyncFact> {
    safe_doc_path(&doc.doc_path)?;
    let expected = doc.sha256();
    let wiki_path = wiki_path_for(&doc.doc_path);
    // Preserve the previous revision before replacing the current page: an
    // advanced document must not silently erase the bytes old task verdicts
    // and audits were judged against. A replay of the same bytes does not
    // rewrite the page.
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

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::WikiDocument;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeWiki {
        docs: Mutex<HashMap<String, String>>,
    }

    #[async_trait::async_trait]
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
    }

    #[test]
    fn sha256_matches_the_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn projection_writes_the_exact_bytes_and_emits_a_verified_fact() {
        let wiki = FakeWiki::default();
        let doc = RepoDocument {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "rev1".into(),
            content: "# Design\nbody\n".into(),
        };
        let fact = project_document(&wiki, &doc, Some("wiki-projector"), None)
            .await
            .unwrap();
        assert_eq!(fact.action, "projected");
        assert_eq!(fact.sha256, Some(sha256_hex(b"# Design\nbody\n")));
        assert_eq!(
            fact.wiki_path.as_deref(),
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
        let wiki = FakeWiki::default();
        let old = RepoDocument {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "rev1".into(),
            content: "old body".into(),
        };
        project_document(&wiki, &old, None, None).await.unwrap();
        let new = RepoDocument {
            source_rev: "rev2".into(),
            content: "new body".into(),
            ..old
        };
        project_document(&wiki, &new, None, None).await.unwrap();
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

    #[test]
    fn a_writeback_proposal_hashes_the_body_and_keeps_its_baseline() {
        let sha = "a".repeat(64);
        let fact = propose_writeback(
            "specs/design.md",
            "new body",
            "rev1",
            &sha,
            "doc-sync/body",
            Some("editor"),
            Some("task-1"),
        )
        .unwrap();
        assert_eq!(fact.action, "writeback_proposed");
        assert_eq!(fact.base_rev.as_deref(), Some("rev1"));
        assert_eq!(fact.proposed_sha256, Some(sha256_hex(b"new body")));
        assert_eq!(fact.object_ref.as_deref(), Some("doc-sync/body"));
        assert!(propose_writeback("specs/design.md", "x", "", &sha, "k", None, None).is_err());
    }
}
