//! Incremental worker-site replica of the append-only object store.
//!
//! Decision: the autonomous system chooses this worker-side incremental
//! replicator instead of a second cross-site SeaweedFS volume cluster. SeaweedFS
//! stays the primary object store on the server site; this replicator walks the
//! object keys in sorted order, keeps a persisted cursor at the last copied
//! key, and downloads only keys that sort after it onto the worker's local
//! disk. Old objects stay on the worker; no full baseline is re-fetched on
//! every pass. The status file publishes the cursor, copied bytes, byte rate
//! and replication lag for the A11/A33 readout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cog_core::ObjectBackend;
use serde::{Deserialize, Serialize};

/// Where the worker-site replicator writes objects and its cursor.
pub const OBJECT_REPLICATOR_DIR_ENV: &str = "COGNEVA_OBJECT_REPLICATOR_DIR";
/// Default destination when the environment does not override it.
pub const OBJECT_REPLICATOR_DEFAULT_DIR: &str = "/worker-objects";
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
    pub copied_bytes_per_second: u64,
    pub replication_lag_seconds: u64,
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
    if key.is_empty() || key.starts_with('/') || key.contains('\\') || key.contains('\0') {
        return Err(format!("object key is not a safe relative path: {key:?}").into());
    }
    let mut path = dir.join(crate::backup::PACKAGE_OBJECTS_DIR);
    for part in key.split('/') {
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
    let partial_dir = dir.join(".partials");
    std::fs::create_dir_all(&partial_dir)?;
    let started = std::time::Instant::now();
    let mut cursor = load_cursor(dir)?;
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
        let partial = partial_dir.join(uuid::Uuid::new_v4().to_string());
        let (bytes, _digest) =
            match crate::pg_wal_archive::download_object_to_file(backend, &key, &partial).await {
                Ok(downloaded) => downloaded,
                Err(error) => {
                    let _ = std::fs::remove_file(&partial);
                    return Err(error);
                }
            };
        if let Err(error) = std::fs::rename(&partial, &dest) {
            let _ = std::fs::remove_file(&partial);
            return Err(error.into());
        }
        cursor.last_key = Some(key.clone());
        cursor.copied_objects = cursor.copied_objects.saturating_add(1);
        cursor.copied_bytes = cursor.copied_bytes.saturating_add(bytes);
        cursor.updated_at = chrono::Utc::now().to_rfc3339();
        save_cursor(dir, &cursor)?;
        copied_objects += 1;
        copied_bytes += bytes;
    }
    let now = chrono::Utc::now();
    let elapsed_duration = started.elapsed();
    let elapsed = elapsed_duration.as_secs_f64();
    let copied_bytes_per_second = if elapsed > 0.0 {
        (copied_bytes as f64 / elapsed).round() as u64
    } else {
        0
    };
    // Measured catch-up lag for this pass: when objects observed in the scan
    // had to be copied, their durable local copy landed at most this many
    // seconds after the scan began. With nothing to copy the replica is caught
    // up, so the lag is zero rather than the wall-clock age of the last copy.
    let replication_lag_seconds = if copied_objects > 0 {
        // A pass that copied objects always took a positive interval; round up
        // so a sub-second catch-up is published as one second rather than
        // reading as the same zero used for a pass with nothing to copy.
        elapsed_duration.as_secs_f64().ceil().max(1.0) as u64
    } else {
        0
    };
    let report = ReplicateReport {
        scanned_keys,
        copied_objects,
        copied_bytes,
        copied_bytes_per_second,
        replication_lag_seconds,
        cursor: cursor.last_key.clone(),
    };
    let status = serde_json::json!({
        "observed_at": now.to_rfc3339(),
        "observed_at_unix": now.timestamp(),
        "replication_lag_seconds": report.replication_lag_seconds,
        "duration_ms": elapsed_duration.as_millis() as u64,
        "copied_bytes_per_second": report.copied_bytes_per_second,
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
            crate::pg_wal_archive::upload_file_to_object_prepared(backend, &key, &path).await?;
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

fn object_key_is_safe(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && !key.ends_with('/')
        && !key.contains('\\')
        && !key.contains('\0')
        && key
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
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
    if !object_key_is_safe(&key) {
        return Err(format!(
            "COGNEVA_GIT_MIRROR_OBJECT_PREFIX produces an unsafe object key: {key:?}"
        )
        .into());
    }
    let (bytes, digest) =
        crate::pg_wal_archive::upload_file_to_object(&backend, &key, Path::new(&path)).await?;
    println!("git-mirror-upload: key={key} bytes={bytes} digest={digest}");
    Ok(())
}

fn object_replicator_dir_from_env() -> PathBuf {
    PathBuf::from(
        std::env::var(OBJECT_REPLICATOR_DIR_ENV)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| OBJECT_REPLICATOR_DEFAULT_DIR.to_string()),
    )
}

pub async fn restore_objects_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let dir = object_replicator_dir_from_env();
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
        } else if entry.file_type()?.is_symlink() {
            tracing::warn!(
                path = %path.display(),
                "object replica restore: symlink skipped; only regular files are uploaded"
            );
        }
    }
    Ok(())
}

pub async fn replicate_objects_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let dir = object_replicator_dir_from_env();
    let report = replicate_objects(&backend, &dir).await?;
    println!(
        "object-replicator: scanned={} copied={} bytes={} bytes_per_second={} lag_seconds={} cursor={}",
        report.scanned_keys,
        report.copied_objects,
        report.copied_bytes,
        report.copied_bytes_per_second,
        report.replication_lag_seconds,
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
    async fn a_failed_rename_leaves_no_partial_file_in_the_replica() {
        let fake = Arc::new(FakeObjects::default());
        fake.put("raw/x", b"data").await.unwrap();
        let backend: Arc<dyn ObjectBackend> = fake.clone();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("objects/raw/x");
        std::fs::create_dir_all(&dest).unwrap();
        let error = replicate_objects(&backend, dir.path()).await.unwrap_err();
        assert!(!error.to_string().is_empty());
        let partials = dir.path().join(".partials");
        let leftovers = std::fs::read_dir(&partials)
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(
            leftovers, 0,
            "a failed replication pass must not leave a partial object behind"
        );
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
        assert!(
            first.replication_lag_seconds >= 1,
            "a pass that copied objects must not report zero lag"
        );
        let status: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("status.json")).unwrap())
                .unwrap();
        assert_eq!(status["cursor"], "raw/b");
        assert!(status.get("replication_mode").is_none());
        assert!(status.get("replication_decision").is_none());
        assert!(status["scanned_keys"].is_u64());
        assert_eq!(status["scanned_keys"], first.scanned_keys);
        assert!(status["copied_objects"].is_u64());
        assert_eq!(status["copied_objects"], first.copied_objects);
        assert_eq!(status["copied_bytes"], first.copied_bytes);
        assert_eq!(status["total_copied_objects"], first.copied_objects);
        assert_eq!(status["total_copied_bytes"], first.copied_bytes);
        assert!(status["total_copied_objects"].is_u64());
        assert!(status["total_copied_bytes"].is_u64());
        assert_eq!(
            status["copied_bytes_per_second"],
            first.copied_bytes_per_second
        );
        assert!(status["duration_ms"].is_u64());
        assert!(status["observed_at"].is_string());
        assert!(status["observed_at_unix"].is_i64());
        assert_eq!(
            status["replication_lag_seconds"], first.replication_lag_seconds,
            "a pass that copied objects publishes its measured catch-up lag"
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
        assert_eq!(
            status["replication_lag_seconds"], second.replication_lag_seconds,
            "a later pass publishes its non-negative catch-up lag"
        );
        assert_eq!(status["copied_objects"], second.copied_objects);
        assert_eq!(status["copied_bytes"], second.copied_bytes);
        assert_eq!(status["cursor"], second.cursor.as_deref().unwrap_or(""));
        let third = replicate_objects(&backend, dir.path()).await.unwrap();
        assert_eq!(third.copied_objects, 0);
        let status: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("status.json")).unwrap())
                .unwrap();
        assert_eq!(
            status["replication_lag_seconds"], 0,
            "a pass with nothing to copy is caught up and must not age the lag"
        );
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
    fn replicator_dir_env_is_trimmed_and_blank_falls_back() {
        std::env::set_var(OBJECT_REPLICATOR_DIR_ENV, "  /tmp/replica  ");
        assert_eq!(
            object_replicator_dir_from_env(),
            PathBuf::from("/tmp/replica")
        );
        std::env::set_var(OBJECT_REPLICATOR_DIR_ENV, "   ");
        assert_eq!(
            object_replicator_dir_from_env(),
            PathBuf::from(OBJECT_REPLICATOR_DEFAULT_DIR)
        );
        std::env::remove_var(OBJECT_REPLICATOR_DIR_ENV);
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
        assert!(object_key_is_safe("ops/mirrors/evolution.bundle"));
        assert!(!object_key_is_safe("../x/evolution.bundle"));
        assert!(!object_key_is_safe("ops//mirrors/evolution.bundle"));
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
        assert!(safe_object_path(dir.path(), "a\\..\\escape").is_err());
        assert!(safe_object_path(dir.path(), "a\0b").is_err());
        assert!(!object_key_is_safe("a\\b"));
        assert!(safe_object_path(dir.path(), "raw/a").is_ok());
    }
}
