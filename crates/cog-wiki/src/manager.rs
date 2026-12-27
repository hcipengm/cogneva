use std::sync::Arc;

use cog_core::{ObjectBackend, SFError, SFResult, SkillRegistry};

use crate::indexer::WikiIndexer;
use crate::search::{ThreeTierSearch, WikiSearchResult};
use crate::text_index::WikiTextIndex;
use crate::vector_index::{IndexOutcome, WikiVectorIndex};

/// Build a [`cog_core::WikiDocument`] from a key and content.
pub(crate) fn wiki_doc_from_key(key: &str, content: &str) -> SFResult<cog_core::WikiDocument> {
    let rel = key.to_string();

    let title = content
        .lines()
        .find(|l| l.trim().starts_with("# "))
        .map(|l| l.trim()[2..].trim().to_string())
        .unwrap_or_else(|| {
            std::path::Path::new(key)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| rel.clone())
        });

    let tags = extract_tags(content);

    Ok(cog_core::WikiDocument {
        path: rel,
        title,
        content: content.to_string(),
        tags: Some(tags),
        created_at: None,
        updated_at: None,
    })
}

fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(stripped) = content.strip_prefix("---") {
        if let Some(end) = stripped.find("---") {
            let fm = &stripped[..end];
            let mut in_tags = false;
            for line in fm.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("tags:") {
                    let rest = rest.trim();
                    if rest.starts_with('[') && rest.ends_with(']') {
                        let inner = &rest[1..rest.len() - 1];
                        for t in inner.split(',') {
                            let tag = t.trim().trim_matches('"').trim_matches('\'');
                            if !tag.is_empty() {
                                tags.push(tag.to_string());
                            }
                        }
                        in_tags = false;
                    }
                } else if in_tags && trimmed.starts_with("- ") {
                    let tag = trimmed[2..].trim().trim_matches('"').trim_matches('\'');
                    if !tag.is_empty() {
                        tags.push(tag.to_string());
                    }
                }
            }
        }
    }
    tags
}

/// Manages the wiki: ingestion, indexing, and querying.
pub struct WikiManager {
    object_backend: Arc<dyn ObjectBackend>,
    key_prefix: String,
    indexer: WikiIndexer,
    /// The semantic face, when this process holds one.
    ///
    /// Held here rather than passed per call because the object store is the
    /// only thing that makes a document, and a caller that had to hand in the
    /// index could hand in a different one -- or none, which is how this wiki
    /// came to answer every query with the keyword face alone while the type
    /// said it could search by meaning.
    vector_index: Option<Arc<WikiVectorIndex>>,
    /// Derived full-text index (Meilisearch in production, BM25 in local mode).
    text_index: Option<Arc<dyn WikiTextIndex>>,
}

impl WikiManager {
    pub fn new(object_backend: Arc<dyn ObjectBackend>) -> Self {
        Self::with_prefix(object_backend, "wiki")
    }

    pub fn with_prefix(object_backend: Arc<dyn ObjectBackend>, prefix: impl Into<String>) -> Self {
        let prefix = prefix.into();
        Self {
            object_backend: object_backend.clone(),
            key_prefix: prefix.clone(),
            indexer: WikiIndexer::with_prefix(object_backend, prefix),
            vector_index: None,
            text_index: None,
        }
    }

    /// Attach the semantic face.
    ///
    /// The index carries its own embedding provider, so a manager built without
    /// one is a manager whose `search` is the keyword tier and nothing else --
    /// a state it reports rather than hides.
    pub fn with_vector_index(mut self, index: Arc<WikiVectorIndex>) -> Self {
        self.vector_index = Some(index);
        self
    }

    /// Attach the derived full-text index. Canonical bytes still live in the
    /// object store; this index only ranks paths for queries.
    pub fn with_text_index(mut self, index: Arc<dyn WikiTextIndex>) -> Self {
        self.text_index = Some(index);
        self
    }

    fn make_key(&self, relative_path: &str) -> String {
        if self.key_prefix.is_empty() {
            relative_path.to_string()
        } else {
            format!("{}/{}", self.key_prefix, relative_path)
        }
    }

    fn strip_prefix(&self, key: &str) -> String {
        if self.key_prefix.is_empty() {
            key.to_string()
        } else {
            let prefix = format!("{}/", self.key_prefix);
            key.strip_prefix(&prefix).unwrap_or(key).to_string()
        }
    }

    /// Ingest a markdown document into the wiki.
    ///
    /// Stores it and, when this manager holds a semantic face, indexes it in
    /// the same call. Indexing here rather than in a pass of its own is what
    /// makes "a document that is in the wiki can be found by meaning" hold: a
    /// face filled by a later sweep is empty until that sweep runs, and an
    /// empty face answers every query with nothing.
    pub async fn ingest_document(
        &self,
        relative_path: impl AsRef<std::path::Path>,
        content: impl Into<String>,
    ) -> SFResult<()> {
        let rel = relative_path.as_ref().to_string_lossy().replace('\\', "/");
        let content = content.into();
        let key = self.make_key(&rel);
        self.object_backend.put(&key, content.as_bytes()).await?;
        self.index_for_text_search(&rel, &content).await;
        self.index_for_semantic_search(&rel, &content).await;
        Ok(())
    }

    /// Refresh the derived text index after the canonical page is stored.
    /// Index failures never fail the ingest: the bytes are already canonical.
    async fn index_for_text_search(&self, rel: &str, content: &str) {
        let Some(index) = self.text_index.as_ref() else {
            return;
        };
        match wiki_doc_from_key(rel, content) {
            Ok(doc) => {
                if let Err(e) = index.index_page(&doc).await {
                    tracing::warn!(
                        path = %rel,
                        error = %e,
                        "canonical wiki page stored; derived text index update failed"
                    );
                }
            }
            Err(e) => tracing::warn!(
                path = %rel,
                error = %e,
                "wiki document could not be described for the derived text index"
            ),
        }
    }

    /// Adopt pages that existed only in the derived index before the object
    /// store became canonical. Runs once, guarded by an object-store marker;
    /// canonical pages are never overwritten.
    pub async fn adopt_legacy_index_documents(&self) -> SFResult<usize> {
        let Some(index) = self.text_index.as_ref() else {
            return Ok(0);
        };
        let marker = self.make_key(".legacy-index-adopted");
        if self.object_backend.exists(&marker).await? {
            return Ok(0);
        }
        let docs = index.list_pages().await?;
        let mut copied = 0usize;
        for doc in docs {
            let key = self.make_key(&doc.path);
            if self.object_backend.exists(&key).await? {
                continue;
            }
            self.object_backend
                .put(&key, doc.content.as_bytes())
                .await?;
            copied += 1;
        }
        self.object_backend.put(&marker, b"1").await?;
        if copied > 0 {
            tracing::info!(
                copied,
                "adopted legacy index-only wiki documents into canonical object storage"
            );
        }
        Ok(copied)
    }

    /// Put one document into the semantic face, reporting what happened.
    ///
    /// Never fails the ingest. By the time this runs the document is already in
    /// the object store, and the keyword face already answers for it; turning a
    /// missing embedder or a refused vector write into an ingest error would
    /// take a working wiki down over a face that is meant to widen it. The
    /// outcome is logged instead, because the difference between "no embedder"
    /// and "indexed" is not otherwise readable from the wiki's own contents.
    async fn index_for_semantic_search(&self, rel: &str, content: &str) {
        let Some(index) = self.vector_index.as_ref() else {
            return;
        };
        let doc = match wiki_doc_from_key(rel, content) {
            Ok(doc) => doc,
            Err(e) => {
                tracing::warn!(
                    "wiki document {} could not be described for indexing: {}",
                    rel,
                    e
                );
                return;
            }
        };
        match index.index_document(&doc).await {
            Ok(IndexOutcome::Indexed) => {}
            Ok(IndexOutcome::NoEmbedder) => tracing::warn!(
                "wiki document {} is stored but not searchable by meaning: no embedding provider is published",
                rel
            ),
            Ok(IndexOutcome::EmptyEmbedding) => tracing::warn!(
                "wiki document {} is stored but not searchable by meaning: the embedding provider returned no vector",
                rel
            ),
            Err(e) => tracing::warn!(
                "wiki document {} is stored but its vector was refused: {}",
                rel,
                e
            ),
        }
    }

    /// Read a document from the wiki by relative path.
    pub async fn read_document(
        &self,
        relative_path: impl AsRef<std::path::Path>,
    ) -> SFResult<cog_core::WikiDocument> {
        let rel = relative_path.as_ref().to_string_lossy().replace('\\', "/");
        let key = self.make_key(&rel);
        match self.object_backend.get(&key).await? {
            Some(data) => {
                let content = String::from_utf8_lossy(&data);
                wiki_doc_from_key(&rel, &content)
            }
            None => Err(cog_core::SFError::IO(format!(
                "document not found: {}",
                rel
            ))),
        }
    }

    /// List all markdown documents in the wiki.
    pub async fn list_documents(&self) -> SFResult<Vec<cog_core::WikiDocument>> {
        let prefix = if self.key_prefix.is_empty() {
            None
        } else {
            Some(format!("{}/", self.key_prefix))
        };
        let keys = self.object_backend.list(prefix.as_deref()).await?;
        let mut docs = Vec::new();
        for key in keys {
            if key.ends_with(".md") && !key.ends_with("index.md") {
                if let Some(data) = self.object_backend.get(&key).await? {
                    let content = String::from_utf8_lossy(&data);
                    let rel = self.strip_prefix(&key);
                    docs.push(wiki_doc_from_key(&rel, &content)?);
                }
            }
        }
        Ok(docs)
    }

    /// Generate `index.md` files for all directories.
    pub async fn generate_indices(&self) -> SFResult<()> {
        self.indexer.generate_indices().await
    }

    /// Rebuild the derived text index from the canonical object store when it
    /// is missing or partial (for example after a lossless restore on a blank
    /// cluster where Meilisearch was not carried in the backup package). The
    /// startup check reads only key names and the Meilisearch document count;
    /// contents are fetched only when a rebuild is actually needed.
    pub async fn reconcile_text_index(&self) -> SFResult<usize> {
        let Some(index) = self.text_index.as_ref() else {
            return Ok(0);
        };
        let prefix = if self.key_prefix.is_empty() {
            None
        } else {
            Some(format!("{}/", self.key_prefix))
        };
        let keys = self.object_backend.list(prefix.as_deref()).await?;
        let canonical_count = keys
            .iter()
            .filter(|key| key.ends_with(".md") && !key.ends_with("index.md"))
            .count();
        if index.document_count().await? == canonical_count {
            return Ok(0);
        }
        let canonical = self.list_documents().await?;
        let expected: std::collections::HashSet<&str> =
            canonical.iter().map(|doc| doc.path.as_str()).collect();
        let indexed = index.list_pages().await?;
        for doc in &indexed {
            if !expected.contains(doc.path.as_str()) {
                index.delete_page(&doc.path).await?;
            }
        }
        for doc in &canonical {
            index.index_page(doc).await?;
        }
        tracing::info!(
            documents = canonical.len(),
            "rebuilt derived text index from canonical object store"
        );
        Ok(canonical.len())
    }

    /// Build the BM25 keyword index.
    pub async fn build_index(&mut self) -> SFResult<()> {
        self.indexer.build_bm25_index().await
    }

    /// Execute a three-tier search across the wiki.
    ///
    /// The vector tier runs whenever this manager holds a semantic face. It
    /// used to be reachable only through a `VectorBackend` argument, and since
    /// a backend cannot turn a query into a vector, a caller passing one still
    /// got nothing back.
    pub async fn search(
        &self,
        query: &str,
        top_k: usize,
        skill_registry: Option<&SkillRegistry>,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let mut search = ThreeTierSearch::new(&self.indexer);
        search.set_text_index(self.text_index.as_deref());
        search.set_vector_index(self.vector_index.as_deref());
        search.set_skill_registry(skill_registry);
        search.execute(query, top_k).await
    }

    /// Perform a single-tier search (e.g., BM25 only).
    pub async fn search_tier(
        &self,
        query: &str,
        tier: cog_core::SearchTier,
        top_k: usize,
    ) -> SFResult<Vec<WikiSearchResult>> {
        let mut search = ThreeTierSearch::new(&self.indexer);
        search.set_text_index(self.text_index.as_deref());
        search.set_vector_index(self.vector_index.as_deref());
        search.execute_single_tier(query, tier, top_k).await
    }

    /// Resolve internal search hits to canonical object-store bytes; an index
    /// or BM25 hit whose page is not in canonical storage is dropped (skill
    /// hits are synthetic and carry no stored object).
    async fn typed_results(
        &self,
        results: Vec<WikiSearchResult>,
    ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let mut typed = Vec::with_capacity(results.len());
        for r in results {
            let source = r.source;
            let score = r.score;
            let path = r.path.clone();
            match WikiManager::read_document(self, &path).await {
                Ok(document) => typed.push(cog_core::WikiSearchResult {
                    document,
                    score,
                    match_type: Some(format!("{source:?}")),
                    highlights: vec![],
                }),
                Err(_error) if source == cog_core::SearchTier::Skill => {
                    typed.push(cog_core::WikiSearchResult {
                        document: cog_core::WikiDocument {
                            path,
                            title: r.title,
                            content: r.excerpt,
                            tags: None,
                            created_at: None,
                            updated_at: None,
                        },
                        score,
                        match_type: Some(format!("{source:?}")),
                        highlights: vec![],
                    });
                }
                Err(error) => tracing::warn!(
                    path = %path,
                    error = %error,
                    "wiki search hit is absent from canonical storage; dropped"
                ),
            }
        }
        Ok(typed)
    }

    /// Resolve vector/semantic hits to canonical bytes; missing objects drop.
    async fn canonicalize_core_results(
        &self,
        results: Vec<cog_core::WikiSearchResult>,
    ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let mut out = Vec::with_capacity(results.len());
        for result in results {
            let path = result.document.path.clone();
            match WikiManager::read_document(self, &path).await {
                Ok(document) => out.push(cog_core::WikiSearchResult {
                    document,
                    score: result.score,
                    match_type: result.match_type,
                    highlights: result.highlights,
                }),
                Err(error) => tracing::warn!(
                    path = %path,
                    error = %error,
                    "wiki semantic hit is absent from canonical storage; dropped"
                ),
            }
        }
        Ok(out)
    }
}

#[async_trait::async_trait]
impl cog_core::WikiBackend for WikiManager {
    async fn health_check(&self) -> bool {
        self.list_documents().await.is_ok()
    }

    fn provider_name(&self) -> &str {
        if self.text_index.is_some() {
            "object-store+meilisearch"
        } else {
            "local-wiki"
        }
    }

    async fn ingest_document(&self, relative_path: &str, content: &str) -> SFResult<()> {
        WikiManager::ingest_document(self, relative_path, content).await
    }

    async fn read_document(&self, relative_path: &str) -> SFResult<cog_core::WikiDocument> {
        WikiManager::read_document(self, relative_path).await
    }

    async fn update_document(&self, relative_path: &str, content: &str) -> SFResult<()> {
        WikiManager::ingest_document(self, relative_path, content).await
    }

    async fn delete_document(&self, relative_path: &str) -> SFResult<()> {
        let key = self.make_key(relative_path);
        self.object_backend.delete(&key).await?;
        // The vector goes with the document. A point left behind is a page the
        // wiki no longer holds that a query can still be handed, and the
        // keyword face cannot undo that: its own copy is gone, so the vector
        // face would be the only place still claiming the page exists.
        let rel = relative_path.replace('\\', "/");
        if let Some(index) = self.text_index.as_ref() {
            if let Err(e) = index.delete_page(&rel).await {
                tracing::warn!(
                    "wiki document {} was removed but its text index entry was not: {}",
                    rel,
                    e
                );
            }
        }
        if let Some(index) = self.vector_index.as_ref() {
            if let Err(e) = index.remove_document(&rel).await {
                tracing::warn!(
                    "wiki document {} was removed but its vector was not: {}",
                    rel,
                    e
                );
            }
        }
        Ok(())
    }

    async fn semantic_search(
        &self,
        query_embedding: &[f32],
        top_k: usize,
    ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let Some(index) = self.vector_index.as_ref() else {
            return Err(SFError::Config(
                "this wiki has no semantic face: no vector index is attached, so a query \
                 embedding cannot be answered here"
                    .into(),
            ));
        };
        let results = index.semantic_search(query_embedding, top_k).await?;
        self.canonicalize_core_results(results).await
    }

    async fn search(&self, query: &str, top_k: usize) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let results = WikiManager::search(self, query, top_k, None).await?;
        self.typed_results(results).await
    }

    async fn search_with_tier(
        &self,
        query: &str,
        top_k: usize,
        tier: cog_core::SearchTier,
    ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let results = WikiManager::search_tier(self, query, tier, top_k).await?;
        self.typed_results(results).await
    }

    async fn search_by_tags(
        &self,
        tags: &[String],
        top_k: usize,
    ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
        let docs = WikiManager::list_documents(self).await?;
        let mut results = Vec::new();
        for doc in docs {
            let doc_tags: std::collections::HashSet<_> = doc
                .tags
                .clone()
                .unwrap_or_default()
                .iter()
                .cloned()
                .collect();
            let query_tags: std::collections::HashSet<_> = tags.iter().cloned().collect();
            let intersection: Vec<_> = doc_tags.intersection(&query_tags).cloned().collect();
            if !intersection.is_empty() {
                let score = intersection.len() as f32 / query_tags.len().max(1) as f32;
                results.push(cog_core::WikiSearchResult {
                    document: doc,
                    score,
                    match_type: Some("tag_match".into()),
                    highlights: intersection,
                });
            }
            if results.len() >= top_k {
                break;
            }
        }
        Ok(results)
    }

    async fn list_documents(&self) -> SFResult<Vec<cog_core::WikiDocument>> {
        WikiManager::list_documents(self).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_index::WikiTextIndex;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryObjects {
        data: Mutex<HashMap<String, Vec<u8>>>,
    }

    #[async_trait::async_trait]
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

    #[derive(Default)]
    struct FakeTextIndex {
        docs: Mutex<HashMap<String, String>>,
        fail_writes: Mutex<bool>,
    }

    #[async_trait::async_trait]
    impl WikiTextIndex for FakeTextIndex {
        async fn health_check(&self) -> bool {
            true
        }
        fn provider_name(&self) -> &str {
            "fake-index"
        }
        async fn index_page(&self, doc: &cog_core::WikiDocument) -> SFResult<()> {
            if *self.fail_writes.lock().unwrap() {
                return Err(SFError::IO("index down".into()));
            }
            self.docs
                .lock()
                .unwrap()
                .insert(doc.path.clone(), doc.content.clone());
            Ok(())
        }
        async fn delete_page(&self, relative_path: &str) -> SFResult<()> {
            self.docs.lock().unwrap().remove(relative_path);
            Ok(())
        }
        async fn search(
            &self,
            query: &str,
            top_k: usize,
        ) -> SFResult<Vec<cog_core::WikiSearchResult>> {
            Ok(self
                .docs
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, content)| content.contains(query))
                .take(top_k)
                .map(|(path, content)| cog_core::WikiSearchResult {
                    document: cog_core::WikiDocument {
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
        async fn list_pages(&self) -> SFResult<Vec<cog_core::WikiDocument>> {
            Ok(self
                .docs
                .lock()
                .unwrap()
                .iter()
                .map(|(path, content)| cog_core::WikiDocument {
                    path: path.clone(),
                    title: String::new(),
                    content: content.clone(),
                    tags: None,
                    created_at: None,
                    updated_at: None,
                })
                .collect())
        }
        async fn reconcile_schema(&self) -> SFResult<()> {
            Ok(())
        }
    }

    fn manager_with(objects: Arc<MemoryObjects>, index: Arc<FakeTextIndex>) -> WikiManager {
        WikiManager::new(objects).with_text_index(index)
    }

    #[tokio::test]
    async fn the_object_store_holds_the_canonical_bytes_and_search_reads_them_back() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        let wiki = manager_with(objects.clone(), index.clone());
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
        let hits = cog_core::WikiBackend::search(&wiki, "stale", 5)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].document.content, "# One\n\ncanonical body");
    }

    #[tokio::test]
    async fn an_index_failure_does_not_lose_the_canonical_document() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        *index.fail_writes.lock().unwrap() = true;
        let wiki = manager_with(objects.clone(), index);
        cog_core::WikiBackend::ingest_document(&wiki, "specs/one.md", "body")
            .await
            .unwrap();
        assert_eq!(
            cog_core::WikiBackend::read_document(&wiki, "specs/one.md")
                .await
                .unwrap()
                .content,
            "body"
        );
        assert!(objects.get("wiki/specs/one.md").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn restored_empty_text_index_is_rebuilt_from_canonical_objects() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        let backend: Arc<dyn ObjectBackend> = objects.clone();
        backend
            .put("wiki/specs/one.md", b"# One\n\nbody one")
            .await
            .unwrap();
        backend
            .put("wiki/concepts/two.md", b"# Two\n\nbody two")
            .await
            .unwrap();
        let wiki = manager_with(objects.clone(), index.clone());
        assert_eq!(wiki.reconcile_text_index().await.unwrap(), 2);
        assert_eq!(
            index
                .docs
                .lock()
                .unwrap()
                .get("specs/one.md")
                .map(String::as_str),
            Some("# One\n\nbody one")
        );
        // A second pass with an already-synced index writes nothing.
        assert_eq!(wiki.reconcile_text_index().await.unwrap(), 0);
        // A stale extra page is removed and an emptied index is refilled.
        index
            .docs
            .lock()
            .unwrap()
            .insert("obsolete.md".into(), "stale".into());
        assert_eq!(wiki.reconcile_text_index().await.unwrap(), 2);
        assert!(!index.docs.lock().unwrap().contains_key("obsolete.md"));
    }

    #[tokio::test]
    async fn deleting_the_canonical_page_removes_its_search_hits() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        let wiki = manager_with(objects, index);
        cog_core::WikiBackend::ingest_document(&wiki, "specs/one.md", "body")
            .await
            .unwrap();
        cog_core::WikiBackend::delete_document(&wiki, "specs/one.md")
            .await
            .unwrap();
        assert!(cog_core::WikiBackend::read_document(&wiki, "specs/one.md")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn legacy_index_only_documents_are_adopted_once() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        index
            .docs
            .lock()
            .unwrap()
            .insert("legacy/old.md".into(), "old body".into());
        let wiki = manager_with(objects.clone(), index);
        assert_eq!(wiki.adopt_legacy_index_documents().await.unwrap(), 1);
        assert_eq!(
            cog_core::WikiBackend::read_document(&wiki, "legacy/old.md")
                .await
                .unwrap()
                .content,
            "old body"
        );
        assert_eq!(wiki.adopt_legacy_index_documents().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn doc_projection_verifies_against_the_canonical_object() {
        let objects = Arc::new(MemoryObjects::default());
        let index = Arc::new(FakeTextIndex::default());
        let wiki = manager_with(objects.clone(), index);
        let doc = crate::doc_sync::RepoDocument {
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
