//! `cogneva wiki project-bundle` — project design documents into the runtime.
//!
//! The private document repository stays where it lives: a host-side projector
//! reads it and feeds one self-verifying JSON bundle (doc_path, source_rev,
//! sha256, content) into this command. No repository path or credentials are
//! configured on the deployment; this process uses the runtime's own database
//! and wiki backend, writes each document under `design-docs/<doc_path>`, reads
//! the bytes back to verify the sha256, and appends the `doc_sync projected`
//! fact to the event stream.

use std::io::Read;
use std::sync::Arc;

use cog_core::contract::event_doc_sync::DocSyncFact;
use cog_core::{SFError, SFResult, WikiBackend};
use cog_wiki::doc_bundle::DesignDocBundle;
use cog_wiki::doc_sync::{project_document, RepoDocument};

pub const USAGE: &str = "\
cogneva wiki <SUBCOMMAND>

SUBCOMMANDS:
    project-bundle [--database-url <url>]
        Read a design-document bundle JSON on stdin, write each document into
        the runtime wiki, verify its sha256 by reading it back, and record the
        projected doc_sync facts. The bundle is refused as a whole when any
        entry has a bad path, duplicate, or mismatched sha256.";

fn resolve_database_url(flag: Option<&str>) -> SFResult<String> {
    if let Some(url) = flag.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(url.to_string());
    }
    if let Ok(url) = std::env::var(cog_core::env::DATABASE_URL) {
        if !url.trim().is_empty() {
            return Ok(url);
        }
    }
    let config = crate::config_loader::load();
    config
        .providers
        .pg
        .options
        .get("connection")
        .and_then(|v| v.as_str())
        .or_else(|| {
            config
                .providers
                .db
                .options
                .get("connection")
                .and_then(|v| v.as_str())
        })
        .map(str::to_string)
        .ok_or_else(|| {
            SFError::Config(
                "database is not configured: set COGNEVA_DATABASE_URL or point \
                 providers.pg.options.connection at it"
                    .into(),
            )
        })
}

async fn build_wiki_backend() -> SFResult<Arc<dyn WikiBackend>> {
    let config = crate::config_loader::load();
    if let Some(wiki_cfg) = config.providers.wiki.as_ref() {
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
            let adapter = cog_wiki::meilisearch::MeilisearchWikiBackend::new(host, api_key, index);
            if WikiBackend::health_check(&adapter).await {
                adapter.reconcile_schema().await?;
                let objects = crate::object_store::backend(&config)?;
                let index_backend: Arc<dyn WikiBackend> = Arc::new(adapter);
                let stored = cog_wiki::ObjectStoredWikiBackend::new(objects, index_backend);
                stored.adopt_legacy_index_documents().await?;
                return Ok(Arc::new(stored));
            }
            return Err(SFError::Config(format!(
                "Meilisearch wiki backend unreachable at {host}"
            )));
        }
    }
    let backend = crate::object_store::backend(&config)?;
    Ok(Arc::new(cog_wiki::WikiManager::new(backend)))
}

async fn project_bundle(database_url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let bundle = DesignDocBundle::parse(text.as_bytes())?;
    let pool = sqlx::PgPool::connect(database_url).await?;
    let wiki = build_wiki_backend().await?;
    let writer = std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "wiki-projector".to_string());
    let state = cog_storage::doc_sync_state(&pool).await?;
    for doc in &bundle.documents {
        let repo_doc = RepoDocument {
            doc_path: doc.doc_path.clone(),
            source_rev: doc.source_rev.clone(),
            content: doc.content.clone(),
        };
        if repo_doc.sha256() != doc.sha256 {
            return Err(format!("{}: sha256 does not match content", doc.doc_path).into());
        }
        let fact = project_document(wiki.as_ref(), &repo_doc, Some("wiki-projector"), None).await?;
        // A projected revision whose bytes match a pending writeback proposal
        // is that proposal committed in the private repository: close the chain
        // before recording the projection.
        for wb in state.writebacks.iter().filter(|wb| {
            wb.state == "pending" && wb.doc_path == doc.doc_path && wb.proposed_sha256 == doc.sha256
        }) {
            let committed = DocSyncFact {
                action: "writeback_committed".into(),
                doc_path: doc.doc_path.clone(),
                source_rev: Some(doc.source_rev.clone()),
                sha256: Some(doc.sha256.clone()),
                base_rev: Some(wb.base_rev.clone()),
                base_sha256: Some(wb.base_sha256.clone()),
                proposed_sha256: None,
                object_ref: Some(wb.object_ref.clone()),
                commit: Some(doc.source_rev.clone()),
                wiki_path: None,
                reason: None,
                task_id: None,
                agent_id: Some(wb.author.clone()),
            };
            cog_storage::record_doc_sync(&pool, &writer, committed).await?;
        }
        let event_id = cog_storage::record_doc_sync(&pool, &writer, fact).await?;
        println!(
            "projected\t{}\t{}\t{}\t{}",
            doc.doc_path, doc.source_rev, doc.sha256, event_id
        );
    }
    Ok(())
}

async fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(format!("wiki needs a subcommand\n\n{USAGE}").into());
    };
    match sub {
        "project-bundle" => {
            let mut database_url: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--database-url" => {
                        i += 1;
                        let value = args.get(i).ok_or("--database-url needs a value")?.clone();
                        database_url = Some(value);
                    }
                    other => return Err(format!("unknown option {other}\n\n{USAGE}").into()),
                }
                i += 1;
            }
            let url = resolve_database_url(database_url.as_deref())?;
            project_bundle(&url).await
        }
        other => Err(format!("unknown wiki subcommand {other:?}\n\n{USAGE}").into()),
    }
}

pub async fn run_from_args() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "wiki")
        .skip(1)
        .collect();
    run(&args).await
}
