//! Brain repository document projection and CAS writeback.
//!
//! The private brain repository is the source of truth. Projection fetches it
//! through the gateway git proxy (zero-credential Pod), reads document/principles
//! bytes at a revision, writes them through the wiki backend, and records the
//! projection facts. Writeback checks the base sha256, commits through the same
//! proxy, and re-projects the committed revision.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use cog_core::contract::event_doc_sync::DocSyncFact;
use cog_core::contract::event_fact::{EventPayload, EventStore, FactEvent};
use cog_core::{SFError, SFResult, WikiBackend};

use crate::design_doc::{project_document, sha256_hex, RepoDocument};
use cog_core::contract::event_doc_sync::{record_rejection, DesignDocWriteback};

fn git(mirror: &Path, args: &[&str]) -> SFResult<String> {
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(mirror)
        .args(args)
        .output()
        .map_err(|e| SFError::Agent(format!("git unavailable: {e}")))?;
    if !out.status.success() {
        return Err(SFError::Agent(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn ensure_mirror(remote_url: &str, mirror: &Path) -> SFResult<String> {
    if !mirror.join("HEAD").exists() {
        if let Some(parent) = mirror.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                SFError::Agent(format!("create brain mirror dir {}: {e}", parent.display()))
            })?;
        }
        git(mirror, &["init", "--bare"])?;
    }
    let _ = git(mirror, &["remote", "remove", "origin"]);
    git(mirror, &["remote", "add", "origin", remote_url])?;
    git(mirror, &["fetch", "--force", "origin", "main"])?;
    git(mirror, &["rev-parse", "FETCH_HEAD"])
}

async fn append_fact(events: &dyn EventStore, fact: &DocSyncFact) -> SFResult<()> {
    let mut event = FactEvent::new(EventPayload::DocSync(fact.clone()));
    event.event_id = Some(events.next_event_id());
    events.append(event).await
}

fn git_show(mirror: &Path, rev: &str, path: &str) -> SFResult<Option<String>> {
    match git(mirror, &["show", &format!("{rev}:{path}")]) {
        Ok(content) => Ok(Some(content)),
        Err(_) => Ok(None),
    }
}

/// Fetch the mirrored source at `remote_url`, project its design, specification
/// and principle markdown files through `wiki`, and record projected facts.
pub async fn sync_brain_docs(
    remote_url: &str,
    mirror: &Path,
    wiki: &dyn WikiBackend,
    events: &Arc<dyn EventStore>,
) -> SFResult<Vec<DocSyncFact>> {
    let rev = ensure_mirror(remote_url, mirror)?;
    let listed = git(
        mirror,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            &rev,
            "--",
            "internal-docs",
            "specs",
            "principles",
        ],
    )?;
    let mut facts = Vec::new();
    for path in listed.lines().map(str::trim).filter(|p| !p.is_empty()) {
        if !path.ends_with(".md") {
            continue;
        }
        let Some(content) = git_show(mirror, &rev, path)? else {
            continue;
        };
        let doc = RepoDocument {
            doc_path: path.to_string(),
            source_rev: rev.clone(),
            content,
        };
        let fact = project_document(wiki, &doc, Some("brain-docs-sync"), None).await?;
        append_fact(events.as_ref(), &fact).await?;
        facts.push(fact);
    }
    Ok(facts)
}

/// CAS writeback: require the current brain blob to match `base_sha256`,
/// commit and push the new bytes through the gateway git proxy, then re-project.
#[allow(clippy::too_many_arguments)]
pub async fn writeback_brain_doc(
    remote_url: &str,
    mirror: &Path,
    wiki: &dyn WikiBackend,
    events: &Arc<dyn EventStore>,
    doc_path: &str,
    content: &str,
    base_sha256: &str,
    agent_id: Option<&str>,
    task_id: Option<&str>,
) -> SFResult<Vec<DocSyncFact>> {
    crate::design_doc::safe_doc_path(doc_path)?;
    if content.trim().is_empty() {
        return Err(SFError::Validation("writeback content is empty".into()));
    }
    let rev = ensure_mirror(remote_url, mirror)?;
    let current = git_show(mirror, &rev, doc_path)?;
    let current_sha = current
        .as_deref()
        .map(|text| sha256_hex(text.as_bytes()))
        .unwrap_or_else(|| sha256_hex(b""));
    if current_sha != base_sha256 {
        let fact = DocSyncFact {
            action: "conflict".into(),
            doc_path: doc_path.to_string(),
            source_rev: Some(rev),
            sha256: Some(current_sha),
            base_rev: Some(base_sha256.to_string()),
            base_sha256: Some(base_sha256.to_string()),
            proposed_sha256: Some(sha256_hex(content.as_bytes())),
            object_ref: None,
            commit: None,
            wiki_path: None,
            reason: Some("base_moved".into()),
            task_id: task_id.map(str::to_string),
            agent_id: agent_id.map(str::to_string),
        };
        append_fact(events.as_ref(), &fact).await?;
        return Ok(vec![fact]);
    }
    let work = mirror.with_extension(format!("work-{}", uuid::Uuid::new_v4()));
    git(
        mirror,
        &["worktree", "add", "--detach", work.to_str().unwrap(), &rev],
    )?;
    let result = (|| -> SFResult<()> {
        let target = work.join(doc_path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SFError::Agent(format!("create doc dir: {e}")))?;
        }
        std::fs::write(&target, content).map_err(|e| SFError::Agent(format!("write doc: {e}")))?;
        let run = |args: &[&str]| -> SFResult<()> {
            let out = Command::new("git")
                .current_dir(&work)
                .args(args)
                .output()
                .map_err(|e| SFError::Agent(format!("git unavailable: {e}")))?;
            if !out.status.success() {
                return Err(SFError::Agent(format!(
                    "git {} failed: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
            Ok(())
        };
        run(&["add", doc_path])?;
        run(&[
            "-c",
            "user.name=brain-docs-sync",
            "-c",
            "user.email=brain-docs-sync@cogneva.local",
            "commit",
            "-m",
            &format!("Update {} via cog-wiki writeback", doc_path),
        ])?;
        run(&["push", remote_url, "HEAD:main"])?;
        Ok(())
    })();
    let _ = git(
        mirror,
        &["worktree", "remove", "--force", work.to_str().unwrap()],
    );
    let _ = std::fs::remove_dir_all(&work);
    result?;
    sync_brain_docs(remote_url, mirror, wiki, events).await
}

/// Concrete writeback service: one instance per process, backed by the brain
/// repository fetched through the gateway git proxy.
pub struct BrainDocsWriteback {
    pub remote_url: String,
    pub mirror: std::path::PathBuf,
    pub wiki: Arc<dyn WikiBackend>,
    pub events: Arc<dyn EventStore>,
}

#[async_trait::async_trait]
impl DesignDocWriteback for BrainDocsWriteback {
    async fn submit_design_writeback(
        &self,
        doc_path: &str,
        content: &str,
        _base_rev: &str,
        base_sha256: &str,
        _object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> SFResult<Vec<DocSyncFact>> {
        if doc_path.starts_with("principles/") {
            record_rejection("path");
            return Err(SFError::Validation(
                "principle documents are projected from brain; they have no runtime writeback"
                    .into(),
            ));
        }
        if let Err(error) = crate::design_doc::safe_doc_path(doc_path) {
            record_rejection("path");
            return Err(error);
        }
        let agent_id = agent_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                record_rejection("identity");
                SFError::Validation("writeback needs an authenticated agent_id".into())
            })?;
        if content.trim().is_empty() {
            record_rejection("blank");
            return Err(SFError::Validation("writeback content is blank".into()));
        }
        let facts = writeback_brain_doc(
            &self.remote_url,
            &self.mirror,
            self.wiki.as_ref(),
            &self.events,
            doc_path,
            content,
            base_sha256,
            Some(agent_id),
            task_id,
        )
        .await?;
        if let Some(conflict) = facts.iter().find(|f| f.action == "conflict") {
            return Err(SFError::Validation(format!(
                "writeback conflict for {doc_path}: {}",
                conflict.reason.as_deref().unwrap_or("base_moved")
            )));
        }
        Ok(facts)
    }
}
