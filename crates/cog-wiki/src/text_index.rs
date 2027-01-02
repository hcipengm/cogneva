//! Derived full-text search index over the wiki's canonical object pages.
//!
//! The object store holds the document bytes; an implementation of this trait
//! only ranks paths for a query. Hits are resolved back to canonical bytes by
//! `WikiManager` before they reach a caller, so an index failure or stale copy
//! can never become a document's content.

use async_trait::async_trait;

use cog_core::{SFResult, WikiDocument, WikiSearchResult};

#[async_trait]
pub trait WikiTextIndex: Send + Sync {
    async fn health_check(&self) -> bool;
    fn provider_name(&self) -> &str;

    /// Index (or replace) one canonical page.
    async fn index_page(&self, doc: &WikiDocument) -> SFResult<()>;

    /// Remove one page from the derived index.
    async fn delete_page(&self, relative_path: &str) -> SFResult<()>;

    /// Rank indexed pages for a query; returned content is a derived copy.
    async fn search(&self, query: &str, top_k: usize) -> SFResult<Vec<WikiSearchResult>>;

    /// Every page currently in the derived index, for one-time adoption of
    /// legacy index-only pages into canonical storage.
    async fn list_pages(&self) -> SFResult<Vec<WikiDocument>>;

    /// Cheap page count used to detect a blank index after restore; backends
    /// with a stats endpoint override this instead of reading every document.
    async fn document_count(&self) -> SFResult<usize> {
        Ok(self.list_pages().await?.len())
    }

    /// Reconcile the index schema before first use.
    async fn reconcile_schema(&self) -> SFResult<()>;

    /// Drop every derived page so a restore can refill the index from the
    /// canonical object store without leaving stale hits behind.
    async fn reset(&self) -> SFResult<()> {
        for page in self.list_pages().await? {
            self.delete_page(&page.path).await?;
        }
        Ok(())
    }
}
