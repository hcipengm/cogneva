//! Git-backed implementation of the private document repository.
//!
//! The sync worker is given a local checkout or bare git directory. It reads
//! the immutable tree at `HEAD`; writebacks advance `HEAD` only with a
//! compare-and-swap against the revision and hash the proposal was based on.
//! Repository credentials and transport stay outside this module: the caller
//! supplies the already-materialized git directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use async_trait::async_trait;
use cog_core::{SFError, SFResult};

use crate::doc_sync::{sha256_hex, DocumentRepository, RepoCommitOutcome, RepoDocument, RepoHead};

// Fixed private-repository layout convention: the first two roots hold design
// documents and specifications, the third holds principles. Everything else
// (memory, ledgers, coordination) is outside this projection.
const DOCUMENT_ROOTS: [&str; 3] = ["internal-docs/", "specs/", "principles/"];

pub struct LocalGitDocumentRepository {
    repo_dir: PathBuf,
}

impl LocalGitDocumentRepository {
    pub fn new(repo_dir: impl AsRef<Path>) -> Self {
        Self {
            repo_dir: repo_dir.as_ref().to_path_buf(),
        }
    }

    fn git(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.repo_dir);
        cmd
    }

    fn run(mut cmd: Command, input: Option<&[u8]>) -> SFResult<Vec<u8>> {
        if input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| SFError::Database(format!("failed to start git: {e}")))?;
        if let Some(bytes) = input {
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .ok_or_else(|| SFError::Database("git stdin unavailable".into()))?
                .write_all(bytes)
                .map_err(|e| SFError::Database(format!("git stdin write failed: {e}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| SFError::Database(format!("git wait failed: {e}")))?;
        if !output.status.success() {
            return Err(SFError::Database(format!(
                "git {} failed: {}",
                cmd.get_args()
                    .map(|a| a.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn head_rev(&self) -> SFResult<String> {
        let mut cmd = self.git();
        cmd.args(["rev-parse", "HEAD"]);
        let out = Self::run(cmd, None)?;
        let rev = String::from_utf8(out)
            .map_err(|e| SFError::Validation(format!("git HEAD is not UTF-8: {e}")))?
            .trim()
            .to_string();
        if rev.is_empty() {
            return Err(SFError::Validation("git HEAD resolved to empty".into()));
        }
        Ok(rev)
    }

    /// The commit that last changed `doc_path` at `rev`.
    ///
    /// A document's revision is per-document: an unrelated commit elsewhere in
    /// the repository must not move every document's `source_rev` and make
    /// every task reference stale.
    fn doc_rev(&self, rev: &str, doc_path: &str) -> SFResult<String> {
        let mut cmd = self.git();
        cmd.args(["rev-list", "-n", "1", rev, "--", doc_path]);
        let out = Self::run(cmd, None)?;
        let doc_rev = String::from_utf8(out)
            .map_err(|e| SFError::Validation(format!("git rev-list is not UTF-8: {e}")))?
            .trim()
            .to_string();
        if doc_rev.is_empty() {
            return Err(SFError::Validation(format!(
                "document {doc_path} has no commit at {rev}"
            )));
        }
        Ok(doc_rev)
    }

    fn read_at(&self, rev: &str, doc_path: &str) -> SFResult<String> {
        validate_doc_path(doc_path)?;
        let mut cmd = self.git();
        cmd.args(["show", &format!("{rev}:{doc_path}")]);
        let out = Self::run(cmd, None).map_err(|_| {
            SFError::Validation(format!("document {doc_path} is not present at {rev}"))
        })?;
        String::from_utf8(out)
            .map_err(|e| SFError::Validation(format!("document {doc_path} is not UTF-8: {e}")))
    }
}

fn validate_doc_path(doc_path: &str) -> SFResult<()> {
    let safe = !doc_path.trim().is_empty()
        && doc_path == doc_path.trim()
        && !doc_path.starts_with('/')
        && !doc_path.starts_with("./")
        && !doc_path.contains('\\')
        && doc_path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if !safe {
        return Err(SFError::Validation(format!(
            "unsafe design-doc path {doc_path:?}"
        )));
    }
    if !DOCUMENT_ROOTS.iter().any(|root| doc_path.starts_with(root)) {
        return Err(SFError::Validation(format!(
            "design-doc path {doc_path:?} is outside the document roots"
        )));
    }
    Ok(())
}

#[async_trait]
impl DocumentRepository for LocalGitDocumentRepository {
    async fn snapshot(&self) -> SFResult<RepoHead> {
        let rev = self.head_rev()?;
        let mut cmd = self.git();
        cmd.args(["ls-tree", "-r", "-z", &rev]);
        let raw = Self::run(cmd, None)?;
        let mut documents = Vec::new();
        for entry in raw.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let text = String::from_utf8(entry.to_vec())
                .map_err(|e| SFError::Validation(format!("git tree entry is not UTF-8: {e}")))?;
            let (meta, path) = text
                .split_once('\t')
                .ok_or_else(|| SFError::Validation("malformed git ls-tree entry".into()))?;
            if !DOCUMENT_ROOTS.iter().any(|root| path.starts_with(root)) {
                continue;
            }
            let mut parts = meta.split_whitespace();
            let mode = parts.next().unwrap_or_default();
            let kind = parts.next().unwrap_or_default();
            if mode == "120000" {
                return Err(SFError::Validation(format!(
                    "document {path} is a symbolic link; symlinks may not escape the repository"
                )));
            }
            if kind != "blob" {
                continue;
            }
            validate_doc_path(path)?;
            let content = self.read_at(&rev, path)?;
            documents.push(RepoDocument {
                doc_path: path.to_string(),
                source_rev: self.doc_rev(&rev, path)?,
                content,
            });
        }
        documents.sort_by(|a, b| a.doc_path.cmp(&b.doc_path));
        Ok(RepoHead {
            source_rev: rev,
            documents,
        })
    }

    async fn read(&self, doc_path: &str) -> SFResult<RepoDocument> {
        validate_doc_path(doc_path)?;
        let rev = self.head_rev()?;
        let content = self.read_at(&rev, doc_path)?;
        Ok(RepoDocument {
            doc_path: doc_path.to_string(),
            source_rev: self.doc_rev(&rev, doc_path)?,
            content,
        })
    }

    async fn commit(
        &self,
        doc_path: &str,
        expected_base_rev: &str,
        expected_base_sha256: &str,
        content: &str,
    ) -> SFResult<RepoCommitOutcome> {
        validate_doc_path(doc_path)?;
        let head = self.head_rev()?;
        let current = self.read(doc_path).await?;
        let current_sha = sha256_hex(current.content.as_bytes());
        if current.source_rev != expected_base_rev || current_sha != expected_base_sha256 {
            return Ok(RepoCommitOutcome::Conflict(current));
        }

        let mut hash = self.git();
        hash.args(["hash-object", "-w", "--stdin"]);
        let blob = String::from_utf8(Self::run(hash, Some(content.as_bytes()))?)
            .map_err(|e| SFError::Database(format!("git hash-object output: {e}")))?
            .trim()
            .to_string();

        let index_path =
            std::env::temp_dir().join(format!("cogneva-doc-sync-index-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_file(&index_path);

        let mut read_tree = self.git();
        read_tree
            .env("GIT_INDEX_FILE", &index_path)
            .args(["read-tree", &head]);
        Self::run(read_tree, None)?;

        let mut update_index = self.git();
        update_index.env("GIT_INDEX_FILE", &index_path).args([
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},{doc_path}"),
        ]);
        Self::run(update_index, None)?;

        let mut write_tree = self.git();
        write_tree
            .env("GIT_INDEX_FILE", &index_path)
            .args(["write-tree"]);
        let tree = String::from_utf8(Self::run(write_tree, None)?)
            .map_err(|e| SFError::Database(format!("git write-tree output: {e}")))?
            .trim()
            .to_string();
        let _ = std::fs::remove_file(&index_path);

        let mut commit_tree = self.git();
        commit_tree
            .env("GIT_AUTHOR_NAME", "cogneva-doc-sync")
            .env("GIT_AUTHOR_EMAIL", "doc-sync@cogneva.invalid")
            .env("GIT_COMMITTER_NAME", "cogneva-doc-sync")
            .env("GIT_COMMITTER_EMAIL", "doc-sync@cogneva.invalid")
            .args([
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                &format!("doc-sync: update {doc_path}"),
            ]);
        let new_commit = String::from_utf8(Self::run(commit_tree, None)?)
            .map_err(|e| SFError::Database(format!("git commit-tree output: {e}")))?
            .trim()
            .to_string();

        let mut update_ref = self.git();
        update_ref.args(["update-ref", "HEAD", &new_commit, &head]);
        if let Err(error) = Self::run(update_ref, None) {
            // Another writer moved HEAD between our read and update: report the
            // current document as a conflict instead of overwriting it.
            let now = self.read(doc_path).await.map_err(|_| error)?;
            return Ok(RepoCommitOutcome::Conflict(now));
        }

        Ok(RepoCommitOutcome::Committed {
            commit: new_commit.clone(),
            source_rev: new_commit,
            sha256: sha256_hex(content.as_bytes()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    fn temp_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cogneva-git-repo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        std::fs::create_dir_all(dir.join("internal-docs")).unwrap();
        std::fs::write(dir.join("internal-docs/design.md"), "old body").unwrap();
        git(&dir, &["add", "internal-docs/design.md"]);
        git(&dir, &["commit", "-q", "-m", "seed"]);
        dir
    }

    #[tokio::test]
    async fn projects_only_document_roots_and_commits_with_cas() {
        let dir = temp_repo();
        let repo = LocalGitDocumentRepository::new(&dir);
        let head = repo.snapshot().await.unwrap();
        assert_eq!(head.documents.len(), 1);
        assert_eq!(head.documents[0].doc_path, "internal-docs/design.md");
        assert_eq!(head.documents[0].content, "old body");

        let current = repo.read("internal-docs/design.md").await.unwrap();
        let outcome = repo
            .commit(
                "internal-docs/design.md",
                &current.source_rev,
                &sha256_hex(current.content.as_bytes()),
                "new body",
            )
            .await
            .unwrap();
        let RepoCommitOutcome::Committed {
            source_rev, commit, ..
        } = outcome
        else {
            panic!("matching baseline must commit");
        };
        assert_eq!(source_rev, commit);
        assert_eq!(
            repo.read("internal-docs/design.md").await.unwrap().content,
            "new body"
        );

        // The old baseline is now stale and must not overwrite the new body.
        let stale = repo
            .commit(
                "internal-docs/design.md",
                &current.source_rev,
                &sha256_hex(current.content.as_bytes()),
                "stale edit",
            )
            .await
            .unwrap();
        assert!(matches!(stale, RepoCommitOutcome::Conflict(_)));
        assert_eq!(
            repo.read("internal-docs/design.md").await.unwrap().content,
            "new body"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unrelated_commits_do_not_stale_an_unchanged_document() {
        let dir = temp_repo();
        std::fs::write(dir.join("internal-docs/other.md"), "other body").unwrap();
        git(&dir, &["add", "internal-docs/other.md"]);
        git(&dir, &["commit", "-q", "-m", "second doc"]);
        let repo = LocalGitDocumentRepository::new(&dir);
        let before = repo.read("internal-docs/design.md").await.unwrap();
        assert_eq!(
            repo.read("internal-docs/other.md")
                .await
                .unwrap()
                .source_rev,
            repo.head_rev().unwrap()
        );

        std::fs::write(dir.join("internal-docs/other.md"), "other changed").unwrap();
        git(&dir, &["add", "internal-docs/other.md"]);
        git(&dir, &["commit", "-q", "-m", "unrelated change"]);

        let after = repo.read("internal-docs/design.md").await.unwrap();
        assert_eq!(
            after.source_rev, before.source_rev,
            "an unrelated commit must not advance the document's revision"
        );
        let outcome = repo
            .commit(
                "internal-docs/design.md",
                &before.source_rev,
                &sha256_hex(before.content.as_bytes()),
                "new design body",
            )
            .await
            .unwrap();
        assert!(
            matches!(outcome, RepoCommitOutcome::Committed { .. }),
            "a writeback against an unchanged document succeeds after unrelated commits"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
