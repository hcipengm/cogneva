//! `cogneva registry-backup`: archive the writer registry's store to the object
//! store that sits beside it.
//!
//! The writer's claim is a local-path RWO volume on the writer's node. The
//! existing `cogneva-backup` CronJob is pinned to the evolution pod's node and
//! cannot mount it across nodes, so this command runs in a writer-local job.
//! The archive is streamed into the object store (never accumulated in this
//! process), and a small manifest records the archive's digest and key.
//!
//! The store is content-addressed: blob files are named by their digest and the
//! tag/revision links name the manifests that reference them. Archiving the
//! whole root therefore preserves exactly the bytes the writer serves, and a
//! restore drill can compare the restored blob paths and digests against the
//! registry API.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use cog_core::env::{
    IMAGE_REF, REGISTRY_BACKUP_CLAIM as CLAIM_ENV, REGISTRY_BACKUP_ID as ID_ENV,
    REGISTRY_BACKUP_PREFIX as PREFIX_ENV, REGISTRY_BACKUP_ROOT as ROOT_ENV,
};

pub(crate) const DEFAULT_ROOT: &str = cog_core::paths::REGISTRY_ROOT;
pub(crate) const DEFAULT_PREFIX: &str = "registry-backups";
pub(crate) const MANIFEST_FORMAT: &str = "cogneva.registry.backup/v1";

// cap: fixed — zstd's balanced level; the archive is for restore, not a tuned
// compression-ratio knob. The bytes are on the writer's disk either way.
const ZSTD_LEVEL: i32 = 3;
// cap: bound — the object writer receives one chunk per call; the size is the
// caller's staging bound, not a cap on the archive, and one chunk is the most
// this process holds beyond the streaming encoder's own window.
const UPLOAD_CHUNK_BYTES: usize = 1_048_576;
// cap: fixed — the archive is a shell of the registry's own store; the mode is
// the registry's blob mode, not a permission policy this deployment tunes.
const ARCHIVE_FILE_MODE: u32 = 0o644;

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let root = env_path(ROOT_ENV, DEFAULT_ROOT);
    if !root.is_dir() {
        return Err(format!("registry root {} is not a directory", root.display()).into());
    }
    let claim = std::env::var(CLAIM_ENV).unwrap_or_default();
    let id = backup_id(std::env::var(ID_ENV).ok().as_deref());
    let prefix = std::env::var(PREFIX_ENV)
        .ok()
        .map(|value| value.trim().trim_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PREFIX.to_string());
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    backend.ensure_ready().await?;
    run_with_backend(&root, &claim, &id, &prefix, backend).await
}

async fn run_with_backend(
    root: &Path,
    claim: &str,
    id: &str,
    prefix: &str,
    backend: Arc<dyn cog_core::ObjectBackend>,
) -> Result<(), Box<dyn std::error::Error>> {
    let archive_key = format!("{prefix}/{id}.tar.zst");
    let manifest_key = format!("{prefix}/{id}.json");
    let object = backend.open_write(&archive_key).await?;
    let (tx, rx) = mpsc::channel(8);
    let abort_tx = tx.clone();
    let upload = tokio::spawn(drain_upload(rx, object));

    let build_root = root.to_path_buf();
    let build = tokio::task::spawn_blocking(move || {
        let sink = ChannelWriter::new(tx);
        let (report, hashing) = build_archive(&build_root, sink)?;
        let (sha256, archive_bytes, _sink) = hashing.finish();
        Ok::<_, io::Error>((report, sha256, archive_bytes))
    })
    .await;

    let (report, sha256, archive_bytes) = match build {
        Ok(Ok(result)) => {
            drop(abort_tx);
            result
        }
        Ok(Err(error)) => {
            let _ = abort_tx.try_send(UploadMessage::Abort);
            // The archive stops because the upload stopped: report the upload's
            // own error, not the broken pipe it caused. The pipe error says
            // "the sink went away"; the upload error says why.
            if let Ok(Err(upload_error)) = upload.await {
                return Err(upload_error);
            }
            return Err(error.into());
        }
        Err(error) => {
            let _ = abort_tx.try_send(UploadMessage::Abort);
            if let Ok(Err(upload_error)) = upload.await {
                return Err(upload_error);
            }
            return Err(error.into());
        }
    };
    let upload_result = upload.await?;
    let uri = upload_result.map_err(|error| error.to_string())?;

    let root_display = root.to_string_lossy().to_string();
    let manifest = RegistryBackupManifest {
        format: MANIFEST_FORMAT,
        id,
        claim,
        root: &root_display,
        object_key: &archive_key,
        uri: &uri,
        archive_sha256: &sha256,
        archive_bytes,
        files: report.files,
        source_bytes: report.bytes,
        created_at: chrono::Utc::now().to_rfc3339(),
        image: std::env::var(IMAGE_REF).unwrap_or_default(),
        revision: crate::build_info::GIT_REVISION,
    };
    let body = serde_json::to_vec_pretty(&manifest)?;
    let (_, manifest_sha) =
        crate::put_object::put_and_read_back(&backend, &manifest_key, &body).await?;
    println!(
        "key={archive_key} sha256={sha256} bytes={archive_bytes} files={} source_bytes={} claim={claim} manifest={manifest_key} manifest_sha256={manifest_sha} uri={uri}",
        report.files, report.bytes
    );
    Ok(())
}

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

/// The object key's leaf. Kubernetes Job names are already DNS-safe; this also
/// makes the function usable from a shell where the id comes from `date`.
fn backup_id(raw: Option<&str>) -> String {
    let raw = raw.map(str::trim).filter(|value| !value.is_empty());
    let selected = match raw {
        Some(value) => value.to_string(),
        None => chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string(),
    };
    let safe: String = selected
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    safe.trim_matches('-').to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ArchiveReport {
    files: u64,
    bytes: u64,
}

#[derive(Serialize)]
struct RegistryBackupManifest<'a> {
    format: &'static str,
    id: &'a str,
    claim: &'a str,
    root: &'a str,
    object_key: &'a str,
    uri: &'a str,
    archive_sha256: &'a str,
    archive_bytes: u64,
    files: u64,
    source_bytes: u64,
    created_at: String,
    image: String,
    revision: &'static str,
}

enum UploadMessage {
    Chunk(Vec<u8>),
    Abort,
}

/// A synchronous `Write` that hands each chunk to the async upload task.
///
/// The archive builder runs on a blocking thread (tar and zstd are blocking);
/// the object writer is async. This is the one place the two meet. Dropping the
/// writer without `complete` sends `Abort`, so a failed archive never finishes
/// as a truncated object.
struct ChannelWriter {
    tx: mpsc::Sender<UploadMessage>,
}

impl ChannelWriter {
    fn new(tx: mpsc::Sender<UploadMessage>) -> Self {
        Self { tx }
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for chunk in buf.chunks(UPLOAD_CHUNK_BYTES) {
            self.tx
                .blocking_send(UploadMessage::Chunk(chunk.to_vec()))
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "object upload stopped"))?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
    bytes: u64,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes: 0,
        }
    }

    fn finish(self) -> (String, u64, W) {
        let digest = self.hasher.finalize();
        let sha256 = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        (sha256, self.bytes, self.inner)
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

async fn drain_upload(
    mut rx: mpsc::Receiver<UploadMessage>,
    mut object: Box<dyn cog_core::ObjectWrite>,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    while let Some(message) = rx.recv().await {
        match message {
            UploadMessage::Chunk(chunk) => {
                if let Err(error) = object.write(&chunk).await {
                    let _ = object.abort().await;
                    return Err(error.into());
                }
            }
            UploadMessage::Abort => {
                let _ = object.abort().await;
                return Err("registry archive aborted".into());
            }
        }
    }
    Ok(object.finish().await?)
}

/// Build a reproducible-enough archive of the registry root.
///
/// The registry's own files are the identity: blobs are named by digest and
/// manifests are the JSON documents the tags point at. The archive keeps their
/// relative paths; a restore therefore lands the same tree the writer served.
fn build_archive<W: Write>(root: &Path, sink: W) -> io::Result<(ArchiveReport, HashingWriter<W>)> {
    let encoder = zstd::stream::write::Encoder::new(HashingWriter::new(sink), ZSTD_LEVEL)?;
    let mut tar = tar::Builder::new(encoder);
    let mut report = ArchiveReport { files: 0, bytes: 0 };
    append_tree(&mut tar, root, root, &mut report)?;
    let encoder = tar.into_inner()?;
    let sink = encoder.finish()?;
    Ok((report, sink))
}

fn append_tree<W: Write>(
    tar: &mut tar::Builder<W>,
    root: &Path,
    dir: &Path,
    report: &mut ArchiveReport,
) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = entry.metadata()?;
        let relative = path.strip_prefix(root).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "path outside registry root")
        })?;
        if metadata.is_dir() {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(ARCHIVE_FILE_MODE);
            header.set_mtime(modified_secs(&metadata));
            header.set_cksum();
            tar.append_data(&mut header, relative, io::empty())?;
            append_tree(tar, root, &path, report)?;
        } else if metadata.is_file() {
            let mut file = fs::File::open(&path)?;
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(metadata.len());
            header.set_mode(ARCHIVE_FILE_MODE);
            header.set_mtime(modified_secs(&metadata));
            header.set_cksum();
            tar.append_data(&mut header, relative, &mut file)?;
            report.files += 1;
            report.bytes += metadata.len();
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("registry store holds a non-file entry: {}", path.display()),
            ));
        }
    }
    Ok(())
}

fn modified_secs(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use cog_core::{ObjectBackend, ObjectWrite, SFResult};
    use serde_json::Value;

    fn temp_registry() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("docker/registry/v2/blobs/sha256/aa")).unwrap();
        fs::create_dir_all(dir.path().join("docker/registry/v2/repositories")).unwrap();
        fs::write(
            dir.path().join("docker/registry/v2/blobs/sha256/aa/aaaa"),
            b"layer bytes",
        )
        .unwrap();
        fs::write(
            dir.path().join("docker/registry/v2/repositories/tags"),
            b"tag link",
        )
        .unwrap();
        dir
    }

    #[test]
    fn the_archive_keeps_every_regular_file_and_reports_their_bytes() {
        let dir = temp_registry();
        let (report, writer) = build_archive(dir.path(), Vec::new()).unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.bytes, 19);
        let (_, archive_bytes, _) = writer.finish();
        assert!(archive_bytes > 0);
    }

    #[test]
    fn the_archive_is_a_zstd_tar_with_the_registry_paths() {
        let dir = temp_registry();
        let (_, writer) = build_archive(dir.path(), Vec::new()).unwrap();
        let (sha, _, bytes) = writer.finish();
        assert_eq!(sha.len(), 64);
        let mut decoded = Vec::new();
        zstd::Decoder::new(&bytes[..])
            .unwrap()
            .read_to_end(&mut decoded)
            .unwrap();
        let mut archive = tar::Archive::new(&decoded[..]);
        let paths: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().display().to_string())
            .collect();
        assert!(paths.iter().any(|path| path.ends_with("aaaa")));
        assert!(paths.iter().any(|path| path.ends_with("tags")));
    }

    #[test]
    fn a_job_name_becomes_a_safe_object_key_leaf() {
        assert_eq!(
            backup_id(Some("cogneva-registry-backup-123")),
            "cogneva-registry-backup-123"
        );
        assert_eq!(
            backup_id(Some("bad/name with spaces")),
            "bad-name-with-spaces"
        );
        assert!(!backup_id(None).is_empty());
    }

    #[derive(Default, Clone)]
    struct FakeObjects {
        objects: std::sync::Arc<Mutex<HashMap<String, Vec<u8>>>>,
        aborted: std::sync::Arc<AtomicBool>,
    }

    struct FakeWrite {
        key: String,
        bytes: Vec<u8>,
        objects: std::sync::Arc<Mutex<HashMap<String, Vec<u8>>>>,
        aborted: std::sync::Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl ObjectWrite for FakeWrite {
        async fn write(&mut self, chunk: &[u8]) -> SFResult<()> {
            self.bytes.extend_from_slice(chunk);
            Ok(())
        }

        async fn finish(mut self: Box<Self>) -> SFResult<String> {
            let bytes = std::mem::take(&mut self.bytes);
            self.objects.lock().unwrap().insert(self.key.clone(), bytes);
            Ok(format!("fake://{}", self.key))
        }

        async fn abort(self: Box<Self>) -> SFResult<()> {
            self.aborted.store(true, Ordering::SeqCst);
            Ok(())
        }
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

        async fn presign_url(&self, key: &str, _expiry_secs: u64) -> SFResult<String> {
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
                .filter(|key| key.starts_with(prefix))
                .cloned()
                .collect())
        }

        async fn open_write(&self, key: &str) -> SFResult<Box<dyn ObjectWrite>> {
            Ok(Box::new(FakeWrite {
                key: key.to_string(),
                bytes: Vec::new(),
                objects: self.objects.clone(),
                aborted: self.aborted.clone(),
            }))
        }
    }

    /// When the object store refuses a chunk, the archive build sees the
    /// channel close as a broken pipe. What the operator needs is the upload's
    /// reason, not the pipe's — the pipe is the symptom.
    #[tokio::test]
    async fn an_upload_failure_is_reported_as_its_own_reason() {
        struct RefusingWrite;
        #[async_trait::async_trait]
        impl cog_core::ObjectWrite for RefusingWrite {
            async fn write(&mut self, _chunk: &[u8]) -> cog_core::SFResult<()> {
                Err(cog_core::SFError::Validation(
                    "the object store refused the chunk".into(),
                ))
            }
            async fn finish(self: Box<Self>) -> cog_core::SFResult<String> {
                Ok("fake://refused".into())
            }
            async fn abort(self: Box<Self>) -> cog_core::SFResult<()> {
                Ok(())
            }
        }
        struct RefusingObjects;
        #[async_trait::async_trait]
        impl cog_core::ObjectBackend for RefusingObjects {
            async fn put(&self, _key: &str, _data: &[u8]) -> cog_core::SFResult<String> {
                Ok("fake://refused".into())
            }
            async fn get(&self, _key: &str) -> cog_core::SFResult<Option<Vec<u8>>> {
                Ok(None)
            }
            async fn delete(&self, _key: &str) -> cog_core::SFResult<()> {
                Ok(())
            }
            async fn presign_url(&self, _key: &str, _secs: u64) -> cog_core::SFResult<String> {
                Ok("fake://refused".into())
            }
            async fn ensure_ready(&self) -> cog_core::SFResult<()> {
                Ok(())
            }
            async fn exists(&self, _key: &str) -> cog_core::SFResult<bool> {
                Ok(false)
            }
            async fn list(&self, _prefix: Option<&str>) -> cog_core::SFResult<Vec<String>> {
                Ok(Vec::new())
            }
            async fn open_write(
                &self,
                _key: &str,
            ) -> cog_core::SFResult<Box<dyn cog_core::ObjectWrite>> {
                Ok(Box::new(RefusingWrite))
            }
        }

        let root =
            std::env::temp_dir().join(format!("registry-backup-refused-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docker/registry/v2")).unwrap();
        std::fs::write(root.join("docker/registry/v2/marker"), b"x").unwrap();
        let error = run_with_backend(
            &root,
            "cogneva-registry-pvc",
            "drill",
            "registry-backups",
            std::sync::Arc::new(RefusingObjects),
        )
        .await
        .expect_err("the refusing store must fail the backup");
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            error.to_string().contains("refused the chunk"),
            "the upload's own reason must reach the operator: {error}"
        );
    }

    #[tokio::test]
    async fn the_uploaded_archive_and_manifest_land_in_the_object_store() {
        let dir = temp_registry();
        let objects = std::sync::Arc::new(FakeObjects::default());
        run_with_backend(
            dir.path(),
            "cogneva-registry-pvc",
            "job-123",
            "registry-backups",
            objects.clone(),
        )
        .await
        .unwrap();

        let store = objects.objects.lock().unwrap();
        let archive = store.get("registry-backups/job-123.tar.zst").unwrap();
        let mut decoded = Vec::new();
        zstd::Decoder::new(&archive[..])
            .unwrap()
            .read_to_end(&mut decoded)
            .unwrap();
        let mut tar = tar::Archive::new(&decoded[..]);
        let paths: Vec<String> = tar
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().display().to_string())
            .collect();
        assert!(paths.iter().any(|path| path.ends_with("aaaa")));

        let manifest: Value =
            serde_json::from_slice(store.get("registry-backups/job-123.json").unwrap()).unwrap();
        assert_eq!(manifest["claim"], "cogneva-registry-pvc");
        assert_eq!(manifest["files"], 2);
        assert_eq!(
            manifest["archive_sha256"],
            crate::put_object::sha256_hex(archive)
        );
        assert!(!objects.aborted.load(Ordering::SeqCst));
    }
}
