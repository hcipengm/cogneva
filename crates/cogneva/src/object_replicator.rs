//! Incremental worker-site replica of the append-only object store.
//!
//! Decision: the autonomous system chooses this worker-side incremental
//! replicator instead of a second cross-site SeaweedFS volume cluster. SeaweedFS
//! stays the primary object store on the server site; this replicator walks the
//! object keys in sorted order, keeps a persisted cursor at the last copied
//! key, and downloads only keys that sort after it onto the worker's local
//! disk. Old objects stay on the worker; no full baseline is re-fetched on
//! every pass. The status file publishes the cursor, copied bytes, byte rate
//! and replication lag for the A11/A33 readout, along with
//! [`REPLICATION_MODE`] and [`REPLICATION_DECISION`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cog_core::ObjectBackend;
use serde::{Deserialize, Serialize};

/// Where the worker-site replicator writes objects and its cursor.
pub const OBJECT_REPLICATOR_DIR_ENV: &str = "COGNEVA_OBJECT_REPLICATOR_DIR";
/// Default destination when the environment does not override it.
pub const OBJECT_REPLICATOR_DEFAULT_DIR: &str = "/worker-objects";
/// The autonomous replication decision published in status and logs.
pub const REPLICATION_MODE: &str = "worker-incremental";
/// Short human-readable statement of the decision, kept beside the mode token.
pub const REPLICATION_DECISION: &str =
    "SeaweedFS stays the server-site primary object store; worker keeps an incremental local replica after the persisted object cursor (no second cross-site SeaweedFS cluster; old objects stay on the worker)";
const CURSOR_FILE: &str = "cursor.json";
const STATUS_FILE: &str = "status.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ObjectCursor {
    last_key: Option<String>,
    copied_objects: u64,
    copied_bytes: u64,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReplicateReport {
    pub scanned_keys: u64,
    pub copied_objects: u64,
    pub copied_bytes: u64,
    pub cursor: Option<String>,
}

fn load_cursor(dir: &Path) -> Result<ObjectCursor, Box<dyn std::error::Error>> {
    let path = dir.join(CURSOR_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ObjectCursor::default()),
        Err(e) => Err(e.into()),
    }
}

fn save_cursor(dir: &Path, cursor: &ObjectCursor) -> Result<(), Box<dyn std::error::Error>> {
    cog_core::atomic_write::write_bytes(
        &dir.join(CURSOR_FILE),
        &serde_json::to_vec_pretty(cursor)?,
        cog_core::atomic_write::Durability::SameKernel,
    )?;
    Ok(())
}

fn safe_object_path(dir: &Path, key: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if key.is_empty() || key.starts_with('/') {
        return Err(format!("object key is not a relative path: {key:?}").into());
    }
    let mut path = dir.join(crate::backup::PACKAGE_OBJECTS_DIR);
    for part in key.split(std::path::MAIN_SEPARATOR) {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("object key has an unsafe path segment: {key:?}").into());
        }
        path.push(part);
    }
    Ok(path)
}

/// Copy objects whose key sorts after the persisted cursor into `dir/objects`.
/// Returns the counts for the pass and updates `cursor.json` after each object
/// so a killed pass resumes at the next uncopied key.
pub async fn replicate_objects(
    backend: &Arc<dyn ObjectBackend>,
    dir: &Path,
) -> Result<ReplicateReport, Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    std::fs::create_dir_all(dir)?;
    let started = std::time::Instant::now();
    let mut cursor = load_cursor(dir)?;
    let previous_updated_at = chrono::DateTime::parse_from_rfc3339(&cursor.updated_at)
        .ok()
        .map(|stamp| stamp.with_timezone(&chrono::Utc));
    let mut keys = backend.list(None).await?;
    keys.sort();
    let scanned_keys = keys.len() as u64;
    let mut copied_objects = 0u64;
    let mut copied_bytes = 0u64;
    for key in keys {
        if key.ends_with('/')
            || crate::backup::OBJECT_STORE_INTERNAL_PREFIXES
                .iter()
                .any(|prefix| key.starts_with(prefix))
        {
            continue;
        }
        if cursor
            .last_key
            .as_deref()
            .is_some_and(|last| key.as_str() <= last)
        {
            continue;
        }
        let dest = safe_object_path(dir, &key)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let partial = std::path::PathBuf::from(format!("{}.partial", dest.display()));
        let (bytes, _digest) =
            crate::pg_wal_archive::download_object_to_file(backend, &key, &partial).await?;
        std::fs::rename(&partial, &dest)?;
        cursor.last_key = Some(key.clone());
        cursor.copied_objects = cursor.copied_objects.saturating_add(1);
        cursor.copied_bytes = cursor.copied_bytes.saturating_add(bytes);
        cursor.updated_at = chrono::Utc::now().to_rfc3339();
        save_cursor(dir, &cursor)?;
        copied_objects += 1;
        copied_bytes += bytes;
    }
    let report = ReplicateReport {
        scanned_keys,
        copied_objects,
        copied_bytes,
        cursor: cursor.last_key.clone(),
    };
    let now = chrono::Utc::now();
    let replication_lag_seconds =
        previous_updated_at.map(|previous| (now - previous).num_seconds().max(0));
    let elapsed = started.elapsed().as_secs_f64();
    let bytes_per_second = if elapsed > 0.0 {
        (report.copied_bytes as f64 / elapsed).round() as u64
    } else {
        0
    };
    let status = serde_json::json!({
        "observed_at": now.to_rfc3339(),
        "observed_at_unix": now.timestamp(),
        "replication_mode": REPLICATION_MODE,
        "replication_decision": REPLICATION_DECISION,
        "replication_lag_seconds": replication_lag_seconds,
        "duration_ms": started.elapsed().as_millis() as u64,
        "copied_bytes_per_second": bytes_per_second,
        "scanned_keys": report.scanned_keys,
        "copied_objects": report.copied_objects,
        "copied_bytes": report.copied_bytes,
        "cursor": report.cursor,
        "total_copied_objects": cursor.copied_objects,
        "total_copied_bytes": cursor.copied_bytes,
    });
    cog_core::atomic_write::write_bytes(
        &dir.join(STATUS_FILE),
        &serde_json::to_vec_pretty(&status)?,
        cog_core::atomic_write::Durability::SameKernel,
    )?;
    Ok(report)
}

/// Re-upload the worker-side object replica tree into the object store,
/// skipping keys the store already holds. Returns `(uploaded, skipped, bytes)`.
pub async fn restore_objects_to_backend(
    backend: &Arc<dyn ObjectBackend>,
    dir: &Path,
) -> Result<(u64, u64, u64), Box<dyn std::error::Error>> {
    let objects = dir.join(crate::backup::PACKAGE_OBJECTS_DIR);
    if !objects.is_dir() {
        return Err(format!(
            "worker object replica directory missing: {}",
            objects.display()
        )
        .into());
    }
    backend.ensure_ready().await?;
    let mut files = Vec::new();
    collect_files(&objects, &objects, &mut files)?;
    files.sort();
    let mut uploaded = 0u64;
    let mut skipped = 0u64;
    let mut bytes = 0u64;
    for (key, path) in files {
        if backend.exists(&key).await? {
            skipped += 1;
            continue;
        }
        let (size, _digest) =
            crate::pg_wal_archive::upload_file_to_object(backend, &key, &path).await?;
        uploaded += 1;
        bytes += size;
    }
    Ok((uploaded, skipped, bytes))
}

/// Whether a mirror bundle is present on disk; an absent bundle is a skipped
/// upload, not an error that breaks a git push.
pub const GIT_MIRROR_BUNDLE_ENV: &str = "COGNEVA_GIT_MIRROR_BUNDLE";
pub const GIT_MIRROR_OBJECT_PREFIX_ENV: &str = "COGNEVA_GIT_MIRROR_OBJECT_PREFIX";
pub const GIT_MIRROR_OBJECT_PREFIX: &str = "git-mirror";

/// Object-store key for the latest mirror bundle; an empty or slashed prefix
/// normalizes to the declared `git-mirror` namespace.
pub fn git_mirror_object_key(prefix: Option<&str>) -> String {
    let prefix = prefix
        .map(str::trim)
        .map(|value| value.trim_matches('/'))
        .filter(|value| !value.is_empty())
        .unwrap_or(GIT_MIRROR_OBJECT_PREFIX);
    format!("{prefix}/evolution.bundle")
}

/// Upload the post-receive mirror bundle to the configured object store.
pub async fn upload_git_mirror_bundle_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var(GIT_MIRROR_BUNDLE_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or("COGNEVA_GIT_MIRROR_BUNDLE is not set")?;
    let prefix = std::env::var(GIT_MIRROR_OBJECT_PREFIX_ENV).ok();
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    backend.ensure_ready().await?;
    let key = git_mirror_object_key(prefix.as_deref());
    let (bytes, digest) =
        crate::pg_wal_archive::upload_file_to_object(&backend, &key, Path::new(&path)).await?;
    println!("git-mirror-upload: key={key} bytes={bytes} digest={digest}");
    Ok(())
}

pub async fn restore_objects_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let dir = PathBuf::from(
        std::env::var(OBJECT_REPLICATOR_DIR_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| OBJECT_REPLICATOR_DEFAULT_DIR.to_string()),
    );
    let (uploaded, skipped, bytes) = restore_objects_to_backend(&backend, &dir).await?;
    println!(
        "object-replicator-restore: uploaded={} skipped={} bytes={}",
        uploaded, skipped, bytes
    );
    Ok(())
}

fn collect_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), Box<dyn std::error::Error>> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_files(root, &path, out)?;
        } else if entry.file_type()?.is_file() {
            let rel = path.strip_prefix(root)?;
            let sep = std::path::MAIN_SEPARATOR.to_string();
            let key = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(&sep);
            out.push((key, path));
        }
    }
    Ok(())
}

pub async fn replicate_objects_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let dir = PathBuf::from(
        std::env::var(OBJECT_REPLICATOR_DIR_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| OBJECT_REPLICATOR_DEFAULT_DIR.to_string()),
    );
    let report = replicate_objects(&backend, &dir).await?;
    let status_path = dir.join(STATUS_FILE);
    let status: serde_json::Value = std::fs::read(&status_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    println!(
        "object-replicator: mode={} scanned={} copied={} bytes={} bytes_per_second={} cursor={}",
        REPLICATION_MODE,
        report.scanned_keys,
        report.copied_objects,
        report.copied_bytes,
        status["copied_bytes_per_second"].as_u64().unwrap_or(0),
        report.cursor.as_deref().unwrap_or("-")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::SFResult;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeObjects {
        objects: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    #[async_trait::async_trait]
    impl ObjectBackend for FakeObjects {
        async fn put(&self, key: &str, data: &[u8]) -> SFResult<String> {
            self.objects
                .lock()
                .unwrap()
                .insert(key.to_string(), data.to_vec());
            Ok(format!("fake://{key}"))
        }
        async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>> {
            Ok(self.objects.lock().unwrap().get(key).cloned())
        }
        async fn delete(&self, key: &str) -> SFResult<()> {
            self.objects.lock().unwrap().remove(key);
            Ok(())
        }
        async fn presign_url(&self, key: &str, _e: u64) -> SFResult<String> {
            Ok(format!("fake://{key}"))
        }
        async fn exists(&self, key: &str) -> SFResult<bool> {
            Ok(self.objects.lock().unwrap().contains_key(key))
        }
        async fn list(&self, prefix: Option<&str>) -> SFResult<Vec<String>> {
            let prefix = prefix.unwrap_or("");
            Ok(self
                .objects
                .lock()
                .unwrap()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect())
        }
        async fn open_write(&self, key: &str) -> SFResult<Box<dyn cog_core::ObjectWrite>> {
            Ok(Box::new(FakeWriter {
                key: key.to_string(),
                bytes: Vec::new(),
                objects: self.objects.clone(),
            }))
        }
    }

    struct FakeWriter {
        key: String,
        bytes: Vec<u8>,
        objects: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ObjectWrite for FakeWriter {
        async fn write(&mut self, chunk: &[u8]) -> SFResult<()> {
            self.bytes.extend_from_slice(chunk);
            Ok(())
        }
        async fn finish(self: Box<Self>) -> SFResult<String> {
            self.objects
                .lock()
                .unwrap()
                .insert(self.key.clone(), self.bytes);
            Ok(format!("fake://{}", self.key))
        }
        async fn abort(self: Box<Self>) -> SFResult<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn only_keys_after_the_cursor_are_copied_and_old_objects_stay() {
        let fake = Arc::new(FakeObjects::default());
        let fixture = [
            ("raw/a", &b"one"[..]),
            ("raw/b", &b"two"[..]),
            ("backup-packages/latest.json", &b"index"[..]),
            ("pg-wal/cogneva-pg2/segment", &b"wal"[..]),
        ];
        for (key, data) in fixture {
            fake.put(key, data).await.unwrap();
        }
        let expected_scanned = fixture.len() as u64;
        let expected_copied = fixture
            .iter()
            .filter(|(key, _)| key.starts_with("raw/"))
            .count() as u64;
        let expected_copied_bytes: u64 = fixture
            .iter()
            .filter(|(key, _)| key.starts_with("raw/"))
            .map(|(_, data)| data.len() as u64)
            .sum();
        let backend: Arc<dyn ObjectBackend> = fake.clone();
        let dir = tempfile::tempdir().unwrap();
        let first = replicate_objects(&backend, dir.path()).await.unwrap();
        assert_eq!(first.scanned_keys, expected_scanned);
        assert_eq!(first.copied_objects, expected_copied);
        assert_eq!(first.copied_bytes, expected_copied_bytes);
        assert_eq!(first.cursor.as_deref(), Some("raw/b"));
        let status: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("status.json")).unwrap())
                .unwrap();
        assert_eq!(status["cursor"], "raw/b");
        assert_eq!(REPLICATION_MODE, "worker-incremental");
        assert!(!REPLICATION_DECISION.is_empty());
        assert_eq!(status["replication_mode"], REPLICATION_MODE);
        assert_eq!(status["replication_decision"], REPLICATION_DECISION);
        assert!(REPLICATION_DECISION.contains("SeaweedFS"));
        assert!(REPLICATION_DECISION.contains("worker"));
        assert!(status["scanned_keys"].is_u64());
        assert_eq!(status["scanned_keys"], first.scanned_keys);
        assert!(status["copied_objects"].is_u64());
        assert_eq!(status["copied_objects"], first.copied_objects);
        assert_eq!(status["copied_bytes"], first.copied_bytes);
        assert_eq!(status["total_copied_objects"], first.copied_objects);
        assert_eq!(status["total_copied_bytes"], first.copied_bytes);
        assert!(status["total_copied_objects"].is_u64());
        assert!(status["total_copied_bytes"].is_u64());
        assert!(status["copied_bytes_per_second"].is_u64());
        assert!(status["duration_ms"].is_u64());
        assert!(status["observed_at"].is_string());
        assert!(status["observed_at_unix"].is_i64());
        assert!(
            status["replication_lag_seconds"].is_null(),
            "first pass has no previous success to measure lag from"
        );
        assert!(!dir.path().join("objects/backup-packages").exists());
        assert!(!dir.path().join("objects/pg-wal").exists());

        let appended = b"three";
        fake.put("raw/c", appended).await.unwrap();
        let second = replicate_objects(&backend, dir.path()).await.unwrap();
        assert_eq!(second.copied_objects, 1);
        assert_eq!(second.copied_bytes, appended.len() as u64);
        assert_eq!(second.cursor.as_deref(), Some("raw/c"));
        assert_eq!(
            std::fs::read(dir.path().join("objects/raw/a")).unwrap(),
            b"one"
        );
        assert_eq!(
            std::fs::read(dir.path().join("objects/raw/c")).unwrap(),
            b"three"
        );
        let status: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("status.json")).unwrap())
                .unwrap();
        assert!(
            status["replication_lag_seconds"]
                .as_i64()
                .is_some_and(|seconds| seconds >= 0),
            "a later pass publishes the non-negative lag since the previous successful pass"
        );
        assert_eq!(status["copied_objects"], second.copied_objects);
        assert_eq!(status["copied_bytes"], second.copied_bytes);
        assert_eq!(status["cursor"], second.cursor.as_deref().unwrap_or(""));
        let cursor = load_cursor(dir.path()).unwrap();
        assert_eq!(
            cursor.copied_objects,
            first.copied_objects + second.copied_objects
        );
        assert_eq!(
            cursor.copied_bytes,
            first.copied_bytes + second.copied_bytes
        );
    }

    #[test]
    fn git_mirror_object_keys_normalize_the_prefix() {
        assert_eq!(git_mirror_object_key(None), "git-mirror/evolution.bundle");
        assert_eq!(
            git_mirror_object_key(Some(" /ops/mirrors/ ")),
            "ops/mirrors/evolution.bundle"
        );
        assert_eq!(
            git_mirror_object_key(Some("///")),
            "git-mirror/evolution.bundle"
        );
    }

    #[tokio::test]
    async fn the_worker_object_replica_can_be_restored_back_to_the_object_store() {
        let fake = Arc::new(FakeObjects::default());
        let backend: Arc<dyn ObjectBackend> = fake.clone();
        backend.put("raw/existing", b"keep").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("objects/raw")).unwrap();
        std::fs::write(dir.path().join("objects/raw/new"), b"restored").unwrap();
        std::fs::write(dir.path().join("objects/raw/existing"), b"old").unwrap();
        let (uploaded, skipped, bytes) = restore_objects_to_backend(&backend, dir.path())
            .await
            .unwrap();
        assert_eq!(uploaded, 1);
        assert_eq!(skipped, 1);
        assert_eq!(bytes, 8);
        assert_eq!(
            fake.get("raw/new").await.unwrap(),
            Some(b"restored".to_vec())
        );
        assert_eq!(
            fake.get("raw/existing").await.unwrap(),
            Some(b"keep".to_vec())
        );
    }

    #[test]
    fn an_object_key_with_dot_segments_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(safe_object_path(dir.path(), "../escape").is_err());
        assert!(safe_object_path(dir.path(), "a//b").is_err());
    }
}
