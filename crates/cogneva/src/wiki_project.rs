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
use cog_core::{SFError, SFResult, StateBackend, WikiBackend};
use cog_wiki::doc_bundle::DesignDocBundle;
use cog_wiki::doc_sync::{project_document, RepoDocument};

pub const USAGE: &str = "\
cogneva wiki <SUBCOMMAND>

SUBCOMMANDS:
    project-bundle [--database-url <url>]
        Read a design-document bundle JSON on stdin, write each document into
        the runtime wiki, verify its sha256 by reading it back, and record the
        projected doc_sync facts. The bundle is refused as a whole when any
        entry has a bad path, duplicate, or mismatched sha256.
    pending-writebacks [--database-url <url>]
        Print the pending writeback proposals as JSON with their proposed
        document bytes decoded, so the host can commit them to the private
        repository and re-project them automatically.
    record-writeback-conflict [--database-url <url>]
        Read one conflict JSON object on stdin and append its doc_sync fact.
    record-writeback-heartbeat
        Stamp the host writeback runner heartbeat file with the current time.
    record-writeback-failure
        Read the failure reason on stdin and record one failed writeback pass.";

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
            let text_index = cog_wiki::meilisearch::MeilisearchTextIndex::new(host, api_key, index);
            if cog_wiki::WikiTextIndex::health_check(&text_index).await {
                text_index.reconcile_schema().await?;
                let objects = crate::object_store::backend(&config)?;
                let manager =
                    cog_wiki::WikiManager::new(objects).with_text_index(Arc::new(text_index));
                manager.adopt_legacy_index_documents().await?;
                return Ok(Arc::new(manager));
            }
            return Err(SFError::Config(format!(
                "Meilisearch wiki backend unreachable at {host}"
            )));
        }
    }
    let backend = crate::object_store::backend(&config)?;
    Ok(Arc::new(cog_wiki::WikiManager::new(backend)))
}

fn wait_proposal_matches(task: &cog_core::Task, doc_path: &str, sha256: &str) -> bool {
    let waiting = task.input.get("wait_reason").and_then(|v| v.as_str())
        == Some("awaiting_design_doc_projection");
    let matching_doc = task
        .input
        .get("wait_proposal")
        .and_then(|p| p.get("doc_path"))
        .and_then(|v| v.as_str())
        == Some(doc_path);
    let matching_sha = task
        .input
        .get("wait_proposal")
        .and_then(|p| p.get("proposed_sha256"))
        .and_then(|v| v.as_str())
        == Some(sha256);
    waiting && matching_doc && matching_sha
}

async fn release_waiting_tasks(
    pool: &sqlx::PgPool,
    doc_path: &str,
    source_rev: &str,
    sha256: &str,
) -> SFResult<()> {
    let workspace = std::env::var(cog_core::env::WORKSPACE_ID)
        .ok()
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let backend = cog_storage::PostgresStateBackend::new(pool.clone());
    let tasks = backend.dag_get_all_tasks(&workspace).await?;
    for mut task in tasks {
        if !wait_proposal_matches(&task, doc_path, sha256) {
            continue;
        }
        if let Some(obj) = task.input.as_object_mut() {
            obj.remove("wait_reason");
            obj.remove("wait_proposal");
            obj.remove("wait_started_at");
        }
        let reference = cog_core::DesignDocRef {
            doc_path: doc_path.to_string(),
            source_rev: source_rev.to_string(),
            sha256: sha256.to_string(),
        };
        if !task.design_docs.contains(&reference) {
            task.design_docs.push(reference);
        }
        backend.dag_set_task(&workspace, &task.id, &task).await?;
    }
    Ok(())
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
        let committed_proposal = state.writebacks.iter().any(|wb| {
            wb.state == "pending" && wb.doc_path == doc.doc_path && wb.proposed_sha256 == doc.sha256
        });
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
        // Only the content a writeback proposal produced releases its waiting
        // tasks; a forward projection of another revision must leave them held.
        if committed_proposal {
            if let Err(error) =
                release_waiting_tasks(&pool, &doc.doc_path, &doc.source_rev, &doc.sha256).await
            {
                eprintln!(
                    "wiki project-bundle: could not release waiting tasks for {}: {error}",
                    doc.doc_path
                );
            }
        }
        println!(
            "projected\t{}\t{}\t{}\t{}",
            doc.doc_path, doc.source_rev, doc.sha256, event_id
        );
    }
    Ok(())
}

async fn record_writeback_heartbeat() -> Result<(), Box<dyn std::error::Error>> {
    let path =
        std::env::var(cog_core::contract::event_doc_sync::DESIGN_DOC_WRITEBACK_HEARTBEAT_ENV)
            .ok()
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| {
                cog_core::contract::event_doc_sync::DESIGN_DOC_WRITEBACK_HEARTBEAT_DEFAULT
                    .to_string()
            });
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, chrono::Utc::now().to_rfc3339())?;
    Ok(())
}

fn decode_pending_content(doc_path: &str, bytes: &[u8]) -> Result<String, String> {
    if doc_path.starts_with("principles/") {
        let sealed: cog_core::SealedBundle = serde_json::from_slice(bytes)
            .map_err(|e| format!("{doc_path}: sealed principle writeback is not JSON: {e}"))?;
        use base64::Engine as _;
        let payload = base64::engine::general_purpose::STANDARD
            .decode(&sealed.payload)
            .map_err(|e| format!("{doc_path}: sealed payload is not base64: {e}"))?;
        return String::from_utf8(payload)
            .map_err(|e| format!("{doc_path}: sealed payload is not UTF-8: {e}"));
    }
    String::from_utf8(bytes.to_vec())
        .map_err(|e| format!("{doc_path}: proposed design document is not UTF-8: {e}"))
}

fn record_writeback_failure_at(
    path: &str,
    reason: &str,
) -> Result<cog_core::contract::event_doc_sync::DesignDocWritebackFailure, Box<dyn std::error::Error>>
{
    let reason = reason.trim();
    let reason = if reason.is_empty() {
        "writeback runner failed without a reason"
    } else {
        reason
    };
    let mut failure: cog_core::contract::event_doc_sync::DesignDocWritebackFailure =
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
    failure.count = failure.count.saturating_add(1);
    failure.at = chrono::Utc::now().to_rfc3339();
    failure.reason = reason.to_string();
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&failure)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(failure)
}

async fn record_writeback_failure() -> Result<(), Box<dyn std::error::Error>> {
    let mut reason = String::new();
    std::io::stdin().read_to_string(&mut reason)?;
    let path = cog_core::contract::event_doc_sync::design_doc_writeback_failure_path();
    record_writeback_failure_at(&path, &reason)?;
    Ok(())
}

async fn pending_writebacks(database_url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let pool = sqlx::PgPool::connect(database_url).await?;
    let state = cog_storage::doc_sync_state(&pool).await?;
    let config = crate::config_loader::load();
    let objects = crate::object_store::backend(&config)?;
    let mut rows = Vec::new();
    for wb in state.writebacks.iter().filter(|wb| wb.state == "pending") {
        let bytes = objects.get(&wb.object_ref).await?.ok_or_else(|| {
            format!(
                "{}: pending writeback object {} is missing",
                wb.doc_path, wb.object_ref
            )
        })?;
        let content = decode_pending_content(&wb.doc_path, &bytes)?;
        rows.push(serde_json::json!({
            "doc_path": wb.doc_path,
            "base_rev": wb.base_rev,
            "base_sha256": wb.base_sha256,
            "proposed_sha256": wb.proposed_sha256,
            "object_ref": wb.object_ref,
            "author": wb.author,
            "content": content,
        }));
    }
    println!("{}", serde_json::to_string(&rows)?);
    Ok(())
}

fn conflict_intent_row(
    doc_path: &str,
    base_rev: &str,
    base_sha256: &str,
    source_rev: &str,
    sha256: &str,
    actor: &str,
) -> cog_core::IntentRow {
    let text = format!(
        "设计文档回写冲突：{doc_path} 的提案基线是 {base_rev}（{base_sha256}），\
         私有仓当前是 {source_rev}（{sha256}）。请决定保留哪一版；\
         其它文档与任务照常继续，不被这一条阻塞。"
    );
    cog_core::IntentRow::new("doc-sync-conflict", actor, "", text, None)
}

async fn record_writeback_conflict(database_url: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let req: serde_json::Value = serde_json::from_str(&text)?;
    let field = |key: &str| -> Result<String, Box<dyn std::error::Error>> {
        req.get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("conflict needs `{key}`").into())
    };
    let writer = std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "wiki-writeback".to_string());
    let fact = DocSyncFact {
        action: "conflict".into(),
        doc_path: field("doc_path")?,
        source_rev: Some(field("source_rev")?),
        sha256: Some(field("sha256")?),
        base_rev: Some(field("base_rev")?),
        base_sha256: Some(field("base_sha256")?),
        proposed_sha256: None,
        object_ref: None,
        commit: None,
        wiki_path: None,
        reason: Some(field("reason")?),
        task_id: None,
        agent_id: Some(field("actor").unwrap_or_else(|_| "wiki-writeback".to_string())),
    };
    let pool = sqlx::PgPool::connect(database_url).await?;
    let doc_path = field("doc_path")?;
    let base_rev = field("base_rev")?;
    let base_sha256 = field("base_sha256")?;
    let source_rev = field("source_rev")?;
    let sha256 = field("sha256")?;
    let actor = field("actor").unwrap_or_else(|_| "wiki-writeback".to_string());
    let event_id = cog_storage::record_doc_sync(&pool, &writer, fact).await?;
    let store = cog_storage::postgres::event_log::EventLogStore::new(pool.clone(), &writer);
    use cog_core::EventStore as _;
    let arrival_id = store.next_event_id();
    let intent = conflict_intent_row(
        &doc_path,
        &base_rev,
        &base_sha256,
        &source_rev,
        &sha256,
        &actor,
    );
    store
        .append(cog_core::intent_received_event(&intent, &arrival_id))
        .await?;
    resolve_conflicted_waiting_tasks(
        &pool,
        &doc_path,
        &base_rev,
        &base_sha256,
        &source_rev,
        &sha256,
    )
    .await?;
    println!("{event_id}\t{arrival_id}");
    Ok(())
}

/// A writeback conflict ends the wait for its own tasks instead of leaving
/// them held by a proposal that can never project. The conflict stays readable
/// on the task while the new intent carries both versions back to the entry.
async fn resolve_conflicted_waiting_tasks(
    pool: &sqlx::PgPool,
    doc_path: &str,
    base_rev: &str,
    base_sha256: &str,
    source_rev: &str,
    sha256: &str,
) -> SFResult<()> {
    let workspace = std::env::var(cog_core::env::WORKSPACE_ID)
        .ok()
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let backend = cog_storage::PostgresStateBackend::new(pool.clone());
    let tasks = backend.dag_get_all_tasks(&workspace).await?;
    for mut task in tasks {
        let waiting = task.input.get("wait_reason").and_then(|v| v.as_str())
            == Some("awaiting_design_doc_projection");
        let matching_doc = task
            .input
            .get("wait_proposal")
            .and_then(|p| p.get("doc_path"))
            .and_then(|v| v.as_str())
            == Some(doc_path);
        if !(waiting && matching_doc) {
            continue;
        }
        if let Some(obj) = task.input.as_object_mut() {
            obj.remove("wait_reason");
            obj.remove("wait_proposal");
            obj.remove("wait_started_at");
            obj.insert(
                "design_doc_conflict".into(),
                serde_json::json!({
                    "doc_path": doc_path,
                    "base_rev": base_rev,
                    "base_sha256": base_sha256,
                    "source_rev": source_rev,
                    "sha256": sha256,
                }),
            );
        }
        backend.dag_set_task(&workspace, &task.id, &task).await?;
    }
    Ok(())
}

async fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(format!("wiki needs a subcommand\n\n{USAGE}").into());
    };
    if matches!(
        sub,
        "project-bundle"
            | "pending-writebacks"
            | "record-writeback-conflict"
            | "record-writeback-heartbeat"
            | "record-writeback-failure"
    ) {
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
        return match sub {
            "project-bundle" => project_bundle(&url).await,
            "pending-writebacks" => pending_writebacks(&url).await,
            "record-writeback-conflict" => record_writeback_conflict(&url).await,
            "record-writeback-heartbeat" => record_writeback_heartbeat().await,
            "record-writeback-failure" => record_writeback_failure().await,
            _ => unreachable!(),
        };
    }
    Err(format!("unknown wiki subcommand {sub:?}\n\n{USAGE}").into())
}

pub async fn run_from_args() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "wiki")
        .skip(1)
        .collect();
    run(&args).await
}

#[cfg(test)]
mod tests {
    use super::decode_pending_content;

    #[test]
    fn writeback_failures_increment_and_keep_the_last_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("writeback.failure");
        let path = path.to_str().unwrap();
        let first = super::record_writeback_failure_at(path, "kubectl exec failed").unwrap();
        assert_eq!(first.count, 1);
        assert_eq!(first.reason, "kubectl exec failed");
        assert!(chrono::DateTime::parse_from_rfc3339(&first.at).is_ok());
        let second = super::record_writeback_failure_at(path, "   ").unwrap();
        assert_eq!(second.count, 2);
        assert_eq!(second.reason, "writeback runner failed without a reason");
        let stored: cog_core::contract::event_doc_sync::DesignDocWritebackFailure =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(stored.count, 2);
    }

    #[test]
    fn a_pending_design_document_is_utf8_and_a_sealed_principle_is_unwrapped() {
        assert_eq!(
            decode_pending_content("internal-docs/x.md", b"# body").unwrap(),
            "# body"
        );
        use base64::Engine as _;
        let sealed = serde_json::json!({
            "alg": "ed25519",
            "key_id": "k1",
            "payload": base64::engine::general_purpose::STANDARD.encode(b"principle body"),
            "signature": "sig",
        });
        assert_eq!(
            decode_pending_content("principles/x.md", sealed.to_string().as_bytes()).unwrap(),
            "principle body"
        );
        assert!(decode_pending_content("principles/x.md", b"not json").is_err());
    }

    #[test]
    fn a_waiting_task_is_released_only_for_the_proposed_bytes() {
        let mut task = cog_core::Task::new(
            "t-wait",
            cog_core::TaskType::DagNode,
            serde_json::json!({
                "wait_reason": "awaiting_design_doc_projection",
                "wait_proposal": {
                    "doc_path": "internal-docs/x.md",
                    "proposed_sha256": "sha-proposed",
                },
            }),
        );
        assert!(super::wait_proposal_matches(
            &task,
            "internal-docs/x.md",
            "sha-proposed"
        ));
        assert!(
            !super::wait_proposal_matches(&task, "internal-docs/x.md", "sha-other"),
            "a projection of other bytes must not release the wait or bind the wrong reference"
        );
        assert!(!super::wait_proposal_matches(
            &task,
            "internal-docs/y.md",
            "sha-proposed"
        ));
        task.input["wait_reason"] = serde_json::json!("something-else");
        assert!(!super::wait_proposal_matches(
            &task,
            "internal-docs/x.md",
            "sha-proposed"
        ));
    }

    #[test]
    fn a_conflict_reflows_a_new_intent_with_both_versions() {
        let row = super::conflict_intent_row(
            "internal-docs/x.md",
            "rev-a",
            "aa",
            "rev-b",
            "bb",
            "evaluator",
        );
        assert_eq!(row.source, "doc-sync-conflict");
        assert_eq!(row.said_by, "evaluator");
        assert!(row.text.contains("internal-docs/x.md"));
        assert!(row.text.contains("rev-a"));
        assert!(row.text.contains("rev-b"));
    }
}
