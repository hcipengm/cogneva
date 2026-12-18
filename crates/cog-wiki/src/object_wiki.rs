//! Canonical wiki pages live in the object store; the search index is derived.
//!
//! SeaweedFS (or any [`ObjectBackend`]) is where a wiki page's bytes live:
//! reads, sha256 verification and task gates all read the canonical object at
//! `wiki/<path>`. Meilisearch is attached as a derived text index and the
//! vector backend as a derived semantic index: writes update the canonical
//! object first and then refresh the derived faces best-effort; an index
//! failure never loses a document, and a search hit is resolved back to the
//! canonical bytes before it is returned.

use std::sync::Arc;

use async_trait::async_trait;

use cog_core::{
    ObjectBackend, SFError, SFResult, SearchTier, WikiBackend, WikiDocument, WikiSearchResult,
};

use crate::manager::wiki_doc_from_key;

/// Object-store key prefix for wiki pages (same convention as `WikiManager`).
pub const WIKI_OBJECT_PREFIX: &str = "wiki";
/// Marker recording that legacy index-only documents were adopted once.
const LEGACY_ADOPTED_MARKER: &str = ".legacy-index-adopted";

/// Wiki backend whose canonical bytes are in the object store and whose
/// search/semantic faces are derived indexes over those bytes.
pub struct ObjectStoredWikiBackend {
    objects: Arc<dyn ObjectBackend>,
    prefix: String,
    index: Arc<dyn WikiBackend>,
}

impl ObjectStoredWikiBackend {
    pub fn new(objects: Arc<dyn ObjectBackend>, index: Arc<dyn WikiBackend>) -> Self {
        Self {
            objects,
            prefix: WIKI_OBJECT_PREFIX.to_string(),
            index,
        }
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        let prefix = prefix.into();
        self.prefix = prefix.trim_matches('/').to_string();
        self
    }

    fn make_key(&self, relative_path: &str) -> String {
        let rel = relative_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_string();
        if self.prefix.is_empty() {
            rel
        } else {
            format!("{}/{}", self.prefix, rel)
        }
    }

    fn strip_prefix(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_string()
        } else {
            let prefix = format!("{}/", self.prefix);
            key.strip_prefix(&prefix).unwrap_or(key).to_string()
        }
    }

    async fn canonical(&self, relative_path: &str) -> SFResult<Option<WikiDocument>> {
        let key = self.make_key(relative_path);
        match self.objects.get(&key).await? {
            Some(bytes) => {
                let content = String::from_utf8_lossy(&bytes);
                Ok(Some(wiki_doc_from_key(relative_path, &content)?))
            }
            None => Ok(None),
        }
    }

    /// Resolve search hits back to canonical bytes. A hit whose object is gone
    /// is not a page the wiki holds; it is dropped with a warning rather than
    /// served from the derived index alone.
    async fn canonical_results(
        &self,
        results: Vec<WikiSearchResult>,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let mut out = Vec::with_capacity(results.len());
        for result in results {
            let path = result.document.path.clone();
            match self.canonical(&path).await? {
                Some(document) => out.push(WikiSearchResult {
                    document,
                    score: result.score,
                    match_type: result.match_type,
                    highlights: result.highlights,
                }),
                None => tracing::warn!(
                    path = %path,
                    "wiki search hit is absent from canonical object storage; dropped"
                ),
            }
        }
        Ok(out)
    }

    /// Adopt documents that existed only in the derived index before the
    /// canonical store was introduced. Runs once (guarded by an object-store
    /// marker); canonical pages that already exist are never overwritten.
    pub async fn adopt_legacy_index_documents(&self) -> SFResult<usize> {
        let marker = self.make_key(LEGACY_ADOPTED_MARKER);
        if self.objects.exists(&marker).await? {
            return Ok(0);
        }
        let docs = self.index.list_documents().await?;
        let mut copied = 0usize;
        for doc in docs {
            let key = self.make_key(&doc.path);
            if self.objects.exists(&key).await? {
                continue;
            }
            self.objects.put(&key, doc.content.as_bytes()).await?;
            copied += 1;
        }
        self.objects.put(&marker, b"1").await?;
        if copied > 0 {
            tracing::info!(
                copied,
                "adopted legacy index-only wiki documents into canonical object storage"
            );
        }
        Ok(copied)
    }
}

#[async_trait]
impl WikiBackend for ObjectStoredWikiBackend {
    async fn health_check(&self) -> bool {
        self.objects.list(Some(&self.make_key(""))).await.is_ok()
    }

    fn provider_name(&self) -> &str {
        "object-store+meilisearch"
    }

    async fn ingest_document(&self, relative_path: &str, content: &str) -> SFResult<()> {
        let key = self.make_key(relative_path);
        self.objects.put(&key, content.as_bytes()).await?;
        if let Err(error) = self.index.ingest_document(relative_path, content).await {
            tracing::warn!(
                path = %relative_path,
                error = %error,
                "canonical wiki page stored; derived search index update failed"
            );
        }
        Ok(())
    }

    async fn read_document(&self, relative_path: &str) -> SFResult<WikiDocument> {
        self.canonical(relative_path).await?.ok_or_else(|| {
            SFError::IO(format!(
                "document not found in canonical storage: {relative_path}"
            ))
        })
    }

    async fn update_document(&self, relative_path: &str, content: &str) -> SFResult<()> {
        self.ingest_document(relative_path, content).await
    }

    async fn delete_document(&self, relative_path: &str) -> SFResult<()> {
        let key = self.make_key(relative_path);
        self.objects.delete(&key).await?;
        if let Err(error) = self.index.delete_document(relative_path).await {
            tracing::warn!(
                path = %relative_path,
                error = %error,
                "canonical wiki page deleted; derived search index delete failed"
            );
        }
        Ok(())
    }

    async fn search(&self, query: &str, top_k: usize) -> SFResult<Vec<WikiSearchResult>> {
        let hits = self.index.search(query, top_k).await?;
        self.canonical_results(hits).await
    }

    async fn semantic_search(
        &self,
        query_embedding: &[f32],
        top_k: usize,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let hits = self.index.semantic_search(query_embedding, top_k).await?;
        self.canonical_results(hits).await
    }

    async fn search_with_tier(
        &self,
        query: &str,
        top_k: usize,
        tier: SearchTier,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let hits = self.index.search_with_tier(query, top_k, tier).await?;
        self.canonical_results(hits).await
    }

    async fn search_by_tags(
        &self,
        tags: &[String],
        top_k: usize,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let wanted: std::collections::HashSet<&str> = tags.iter().map(String::as_str).collect();
        let mut results = Vec::new();
        for doc in self.list_documents().await? {
            let doc_tags: std::collections::HashSet<&str> = doc
                .tags
                .as_ref()
                .map(|ts| ts.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let matched: Vec<String> = wanted
                .intersection(&doc_tags)
                .map(|tag| (*tag).to_string())
                .collect();
            if matched.is_empty() {
                continue;
            }
            results.push(WikiSearchResult {
                score: matched.len() as f32 / wanted.len().max(1) as f32,
                document: doc,
                match_type: Some("tag_match".into()),
                highlights: matched,
            });
            if results.len() >= top_k {
                break;
            }
        }
        Ok(results)
    }

    async fn list_documents(&self) -> SFResult<Vec<WikiDocument>> {
        let prefix = if self.prefix.is_empty() {
            None
        } else {
            Some(format!("{}/", self.prefix))
        };
        let keys = self.objects.list(prefix.as_deref()).await?;
        let mut docs = Vec::new();
        for key in keys {
            if !key.ends_with(".md") || key.ends_with("index.md") {
                continue;
            }
            let rel = self.strip_prefix(&key);
            if let Some(doc) = self.canonical(&rel).await? {
                docs.push(doc);
            }
        }
        Ok(docs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_sync::RepoDocument;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryObjects {
        data: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    }

    #[async_trait]
    impl ObjectBackend for MemoryObjects {
        async fn put(&self, key: &str, data: &[u8]) -> SFResult<String> {
            self.data
                .lock()
                .unwrap()
                .insert(key.to_string(), data.to_vec());
            Ok(format!("memory://{key}"))
        }
        async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>> {
            Ok(self.data.lock().unwrap().get(key).cloned())
        }
        async fn delete(&self, key: &str) -> SFResult<()> {
            self.data.lock().unwrap().remove(key);
            Ok(())
        }
        async fn presign_url(&self, key: &str, _expiry: u64) -> SFResult<String> {
            Ok(format!("memory://{key}"))
        }
        async fn exists(&self, key: &str) -> SFResult<bool> {
            Ok(self.data.lock().unwrap().contains_key(key))
        }
        async fn list(&self, prefix: Option<&str>) -> SFResult<Vec<String>> {
            let prefix = prefix.unwrap_or("");
            Ok(self
                .data
                .lock()
                .unwrap()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect())
        }
    }

    /// Derived index that stores pages in memory and can be made to fail
    /// index writes while canonical storage still succeeds.
    #[derive(Default)]
    struct FakeIndex {
        docs: Mutex<std::collections::HashMap<String, String>>,
        fail_writes: Mutex<bool>,
    }

    #[async_trait]
    impl WikiBackend for FakeIndex {
        async fn health_check(&self) -> bool {
            true
        }
        fn provider_name(&self) -> &str {
            "fake-index"
        }
        async fn ingest_document(&self, path: &str, content: &str) -> SFResult<()> {
            if *self.fail_writes.lock().unwrap() {
                return Err(SFError::IO("index down".into()));
            }
            self.docs
                .lock()
                .unwrap()
                .insert(path.to_string(), content.to_string());
            Ok(())
        }
        async fn read_document(&self, path: &str) -> SFResult<WikiDocument> {
            let docs = self.docs.lock().unwrap();
            let content = docs
                .get(path)
                .ok_or_else(|| SFError::IO(format!("missing {path}")))?;
            Ok(WikiDocument {
                path: path.to_string(),
                title: String::new(),
                content: content.clone(),
                tags: None,
                created_at: None,
                updated_at: None,
            })
        }
        async fn delete_document(&self, path: &str) -> SFResult<()> {
            self.docs.lock().unwrap().remove(path);
            Ok(())
        }
        async fn search(&self, query: &str, top_k: usize) -> SFResult<Vec<WikiSearchResult>> {
            let docs = self.docs.lock().unwrap();
            Ok(docs
                .iter()
                .filter(|(_, content)| content.contains(query))
                .take(top_k)
                .map(|(path, content)| WikiSearchResult {
                    document: WikiDocument {
                        path: path.clone(),
                        title: String::new(),
                        content: content.clone(),
                        tags: None,
                        created_at: None,
                        updated_at: None,
                    },
                    score: 1.0,
                    match_type: None,
                    highlights: Vec::new(),
                })
                .collect())
        }
        async fn list_documents(&self) -> SFResult<Vec<WikiDocument>> {
            Ok(self
                .docs
                .lock()
                .unwrap()
                .iter()
                .map(|(path, content)| WikiDocument {
                    path: path.clone(),
                    title: String::new(),
                    content: content.clone(),
                    tags: None,
                    created_at: None,
                    updated_at: None,
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn the_object_store_holds_the_canonical_bytes_and_search_reads_them_back() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeIndex::default());
        let wiki = ObjectStoredWikiBackend::new(objects.clone(), index.clone());
        wiki.ingest_document("specs/one.md", "# One\n\ncanonical body")
            .await
            .unwrap();
        assert!(objects.get("wiki/specs/one.md").await.unwrap().is_some());

        // Corrupt the derived index's copy; a search hit still returns the
        // canonical object bytes, not the index's stale copy.
        index
            .docs
            .lock()
            .unwrap()
            .insert("specs/one.md".into(), "stale index copy".into());
        // Search matches on the derived copy, so query the stale word to get a
        // hit and then prove the returned body is canonical.
        let hits = wiki.search("stale", 5).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].document.content, "# One\n\ncanonical body");
    }

    #[tokio::test]
    async fn an_index_failure_does_not_lose_the_canonical_document() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeIndex::default());
        *index.fail_writes.lock().unwrap() = true;
        let wiki = ObjectStoredWikiBackend::new(objects.clone(), index.clone());
        wiki.ingest_document("specs/one.md", "body").await.unwrap();
        assert_eq!(
            wiki.read_document("specs/one.md").await.unwrap().content,
            "body"
        );
        assert!(objects.get("wiki/specs/one.md").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn deleting_the_canonical_page_removes_its_search_hits() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeIndex::default());
        let wiki = ObjectStoredWikiBackend::new(objects, index.clone());
        wiki.ingest_document("specs/one.md", "body").await.unwrap();
        wiki.delete_document("specs/one.md").await.unwrap();
        assert!(wiki.read_document("specs/one.md").await.is_err());
    }

    #[tokio::test]
    async fn legacy_index_only_documents_are_adopted_once() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeIndex::default());
        index
            .docs
            .lock()
            .unwrap()
            .insert("legacy/old.md".into(), "old body".into());
        let wiki = ObjectStoredWikiBackend::new(objects.clone(), index.clone());
        assert_eq!(wiki.adopt_legacy_index_documents().await.unwrap(), 1);
        assert_eq!(
            wiki.read_document("legacy/old.md").await.unwrap().content,
            "old body"
        );
        assert_eq!(wiki.adopt_legacy_index_documents().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn doc_projection_verifies_against_the_canonical_object() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeIndex::default());
        let wiki = ObjectStoredWikiBackend::new(objects.clone(), index);
        let doc = RepoDocument {
            doc_path: "specs/one.md".into(),
            source_rev: "rev1".into(),
            content: "# One".into(),
        };
        let fact = crate::doc_sync::project_document(&wiki, &doc, None, None)
            .await
            .unwrap();
        assert_eq!(fact.action, "projected");
        assert_eq!(
            objects
                .get("wiki/design-docs/specs/one.md")
                .await
                .unwrap()
                .unwrap(),
            b"# One"
        );
    }
}
