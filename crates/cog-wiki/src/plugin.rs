//! Wiki plugin — implements [`cog_core::SystemPlugin`].

use std::sync::Arc;
use tracing::{info, warn};

/// Wiki plugin that self-assembles and publishes the wiki backend.
pub struct WikiPlugin {
    initialized: bool,
    doc_sync_service: Option<Arc<dyn cog_core::contract::event_doc_sync::DocSyncService>>,
}

impl WikiPlugin {
    /// Create a plugin that will build the wiki backend during `init`.
    pub fn new() -> Self {
        Self {
            initialized: false,
            doc_sync_service: None,
        }
    }
}

impl Default for WikiPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for WikiPlugin {
    fn name(&self) -> &'static str {
        "wiki"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if self.initialized {
            return Ok(());
        }

        let config = ctx.config();
        let wiki_adapter = build_wiki_adapter(config, ctx).await?;

        if let Some(ref backend) = wiki_adapter {
            ctx.publish_service(backend.clone());
            info!("WikiPlugin wiki backend published");

            // 把来源读成页面这一步交给名册上的员工。这里交出去的只是「怎么把活
            // 递给名册」，不是「谁来干」：名册上任何一位都能接，账记在接活的人
            // 名下。编排器在这一刻还没解析，所以它是首次使用时才解析的句柄。
            let distiller = crate::WorkItemDistiller::new(
                backend.clone(),
                std::sync::Arc::new(crate::OrchestratorHandoff::new(ctx.clone())),
            );
            ctx.publish_service::<dyn cog_core::WikiDistiller>(std::sync::Arc::new(distiller));
            info!("WikiPlugin wiki distiller published");

            // The private repository is mounted/checked out by operations; its
            // path is deployment input, never embedded in the public tree.
            if let Ok(repo_dir) = std::env::var(cog_core::env::DOC_REPO_DIR) {
                if !repo_dir.trim().is_empty() {
                    if let Some(events) = ctx.consume_service::<dyn cog_core::EventStore>() {
                        let repo =
                            std::sync::Arc::new(crate::LocalGitDocumentRepository::new(repo_dir));
                        let mut service =
                            crate::WikiDocSyncService::new(repo, backend.clone(), events);
                        if let Ok(key) = std::env::var(cog_core::env::PRINCIPLE_VERIFY_KEY_B64) {
                            if !key.trim().is_empty() {
                                service = service.with_principle_key(key);
                            }
                        }
                        if let Ok(key_id) = std::env::var(cog_core::env::PRINCIPLE_KEY_ID) {
                            if !key_id.trim().is_empty() {
                                service = service.with_principle_key_id(key_id);
                            }
                        }
                        let service: Arc<dyn cog_core::contract::event_doc_sync::DocSyncService> =
                            Arc::new(service);
                        ctx.publish_service(service.clone());
                        self.doc_sync_service = Some(service);
                        info!("WikiPlugin design-document sync service published");
                    } else {
                        warn!(
                            "COGNEVA_DOC_REPO_DIR is set but no EventStore is published; \
                             design-document sync is not wired"
                        );
                    }
                }
            }
        } else {
            info!("WikiPlugin no wiki backend configured");
        }

        // The retrieval series is seeded before the backend is built, and
        // whether or not a wiki layer was found: a process that reaches no wiki
        // is exactly the one that will write no retrieval cell, so its zeros
        // are what has to stay readable.
        let metrics = ctx.consume_service::<dyn cog_core::MetricsBackend>();
        match metrics {
            Some(ref backend) => {
                cog_core::contract::knowledge::seed_retrieval_cells(backend).await;
            }
            None => warn!(
                "no metrics backend published; the knowledge retrieval cells \
                 will neither be seeded nor recorded"
            ),
        }

        // Build and publish UnifiedKnowledgeBackend when possible.
        if let Some(ref wiki) = wiki_adapter {
            // All three services are wired as handles rather than read here. The
            // memory plugin publishes them and it initialises in this plugin's
            // own layer, where plugins initialise concurrently -- so a read
            // here yields a service only when that plugin's init happens to
            // finish first. The handles resolve on first use instead, which is
            // after every init has returned.
            let mut unified = crate::UnifiedKnowledgeBackend::new()
                .with_wiki(wiki.clone())
                .with_memory_late(cog_core::LateService::new(ctx.clone()))
                .with_embedding_late(cog_core::LateService::new(ctx.clone()))
                .with_reranker_late(cog_core::LateService::new(ctx.clone()));
            // The retrieval outcome series is the only place that separates a
            // layer this process does not hold from a layer that answered with
            // nothing, and the plugin context is in hand only here.
            if let Some(backend) = metrics {
                unified = unified.with_metrics(backend);
            }
            ctx.publish_service::<dyn cog_core::KnowledgeBackend>(Arc::new(unified));
            info!("WikiPlugin KnowledgeBackend published");
        }

        self.initialized = true;
        Ok(())
    }

    async fn start(&self, _ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        // Project the configured private repository once the process is up.
        // Later changes are projected by the writeback chain or an explicit
        // `/api/v1/wiki/doc-sync/project` call; no unmeasured timer is invented.
        if let Some(service) = self.doc_sync_service.as_ref() {
            match service
                .project_snapshot(Some("doc-sync-worker"), None)
                .await
            {
                Ok(facts) => info!(count = facts.len(), "design documents projected into wiki"),
                Err(error) => warn!(
                    error = %error,
                    "design-document startup projection failed; the previous projection stays readable"
                ),
            }
            let reader = _ctx
                .consume_service::<dyn cog_core::contract::event_doc_sync::DesignDocStatusReader>();
            let objects = _ctx.consume_service::<dyn cog_core::ObjectBackend>();
            if let (Some(reader), Some(objects)) = (reader, objects) {
                match reader.pending_writebacks().await {
                    Ok(pending) => {
                        for wb in pending {
                            if let Err(error) =
                                retry_pending_writeback(service.as_ref(), objects.as_ref(), &wb)
                                    .await
                            {
                                warn!(
                                    doc_path = %wb.doc_path,
                                    error = %error,
                                    "pending writeback retry failed"
                                );
                            }
                        }
                    }
                    Err(error) => warn!(error = %error, "could not read pending writebacks"),
                }
            }
        }
        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        info!("WikiPlugin shutdown");
        Ok(())
    }
}

/// Read a pending proposal's bytes from the object key carried in
/// `object_ref`, with a fallback for older records that stored the legacy
/// content-addressed key (or a URI containing the key).
async fn read_proposal_object(
    objects: &dyn cog_core::ObjectBackend,
    wb: &cog_core::contract::event_doc_sync::DocWritebackView,
) -> cog_core::SFResult<Option<Vec<u8>>> {
    if let Some(bytes) = objects.get(&wb.object_ref).await? {
        return Ok(Some(bytes));
    }
    let legacy = if wb.doc_path.starts_with("principles/") {
        wb.object_ref
            .find("doc-sync/sealed/")
            .map(|at| wb.object_ref[at..].to_string())
    } else {
        Some(format!("doc-sync/{}", wb.proposed_sha256))
    };
    match legacy {
        Some(key) if key != wb.object_ref => objects.get(&key).await,
        _ => Ok(None),
    }
}

/// Retry one pending proposal through the path its document root requires:
/// principles must pass sealed-bundle verification, design documents take the
/// plain writeback path.
async fn retry_pending_writeback(
    service: &dyn cog_core::contract::event_doc_sync::DocSyncService,
    objects: &dyn cog_core::ObjectBackend,
    wb: &cog_core::contract::event_doc_sync::DocWritebackView,
) -> cog_core::SFResult<()> {
    let Some(bytes) = read_proposal_object(objects, wb).await? else {
        return Err(cog_core::SFError::Validation(format!(
            "pending writeback object is missing: {}",
            wb.object_ref
        )));
    };
    if wb.doc_path.starts_with("principles/") {
        service
            .submit_principle_writeback(
                &wb.doc_path,
                &bytes,
                &wb.base_rev,
                &wb.base_sha256,
                &wb.object_ref,
                Some(wb.author.as_str()),
                None,
            )
            .await?;
    } else {
        let content = String::from_utf8(bytes).map_err(|e| {
            cog_core::SFError::Validation(format!("pending writeback bytes are not UTF-8: {e}"))
        })?;
        service
            .submit_design_writeback(
                &wb.doc_path,
                &content,
                &wb.base_rev,
                &wb.base_sha256,
                &wb.object_ref,
                Some(wb.author.as_str()),
                None,
            )
            .await?;
    }
    Ok(())
}

/// Build the wiki's semantic face over whatever this process holds.
///
/// Returns `None` when no vector store is published, which is a wiki that
/// answers by keyword only. That is a state worth a warning at wiring time and
/// not a silence: every query whose words no page uses comes back empty from
/// such a wiki, and nothing downstream can tell that from a wiki that holds
/// nothing relevant.
fn build_vector_index(ctx: &cog_core::PluginContext) -> Option<Arc<crate::WikiVectorIndex>> {
    let Some(vector) = ctx.consume_service::<dyn cog_core::VectorBackend>() else {
        warn!(
            "no VectorBackend published; the wiki will answer by keyword only and a query \
             whose words no page uses will find nothing"
        );
        return None;
    };
    Some(Arc::new(crate::WikiVectorIndex::new(
        vector,
        crate::vector_index::DEFAULT_WIKI_COLLECTION,
        cog_core::LateService::new(ctx.clone()),
    )))
}

async fn build_wiki_adapter(
    config: &cog_core::Config,
    ctx: &cog_core::PluginContext,
) -> cog_core::SFResult<Option<Arc<dyn cog_core::WikiBackend>>> {
    let strict = config.system.strict_persistence;
    let vector_index = build_vector_index(ctx);
    // Read once here, before either branch moves the index into the backend:
    // whether the wiki can search by meaning is the one fact about this wiring
    // that no later reading of the wiki's own contents can recover.
    let has_semantic_face = vector_index.is_some();

    if let Some(ref wiki_cfg) = config.providers.wiki {
        if wiki_cfg.enabled && wiki_cfg.provider == "meilisearch" {
            let host = wiki_cfg
                .options
                .get("host")
                .and_then(|v| v.as_str())
                .unwrap_or("http://localhost:7700");
            let api_key = wiki_cfg.options.get("api_key").and_then(|v| v.as_str());
            let index = wiki_cfg
                .options
                .get("index")
                .and_then(|v| v.as_str())
                .unwrap_or("wiki");
            let mut adapter = crate::meilisearch::MeilisearchWikiBackend::new(host, api_key, index);
            if let Some(index) = vector_index.clone() {
                adapter = adapter.with_vector_index(index);
            }
            if cog_core::WikiBackend::health_check(&adapter).await {
                adapter.reconcile_schema().await.map_err(|e| {
                    cog_core::SFError::Config(format!(
                        "Meilisearch wiki schema reconciliation failed: {e}"
                    ))
                })?;
                tracing::info!(
                    "WikiBackend initialized: provider=meilisearch host={} index={} semantic={}",
                    host,
                    index,
                    has_semantic_face
                );
                return Ok(Some(Arc::new(adapter)));
            }
            if strict {
                return Err(cog_core::SFError::Config(format!(
                    "Meilisearch wiki backend unreachable at {}; the configured provider would silently fall back to the local wiki (strict_persistence=true)",
                    host
                )));
            }
            tracing::warn!(
                "Meilisearch wiki backend unreachable at {}; falling back to local wiki",
                host
            );
        }
    }

    let Some(object_backend) = ctx.consume_service::<dyn cog_core::ObjectBackend>() else {
        if strict {
            return Err(cog_core::SFError::Config(
                "No ObjectBackend available for the wiki backend (strict_persistence=true)".into(),
            ));
        }
        return Ok(None);
    };
    let mut adapter = crate::WikiManager::new(object_backend);
    if let Some(index) = vector_index {
        adapter = adapter.with_vector_index(index);
    }
    tracing::info!(
        "WikiBackend initialized: provider=local-wiki prefix=wiki semantic={}",
        has_semantic_face
    );
    Ok(Some(Arc::new(adapter)))
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "wiki",
    // Same reasoning as cog-memory: the ObjectBackend is consumed during init,
    // and same-layer plugins init in parallel, so the edge must be declared or
    // the consume races with storage's init.
    requires: &["storage"],
    optional_requires: &[],
    factory: || Box::new(WikiPlugin::new()),
};
