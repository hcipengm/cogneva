//! `cogneva registry-restore`: restore a writer registry archive from the object
//! store.
//!
//! The backup command stores a zstd-compressed tar of the registry root and a
//! manifest naming that object's digest, byte count, file count and source
//! bytes. Restoring is a drill as much as it is a recovery path: the archive is
//! checked against the manifest before anything is written, the tar is checked
//! for paths and entry types before extraction, and the destination must be an
//! empty directory. A failed archive therefore does not leave a half-written
//! registry behind.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

const RESTORE_ROOT_ENV: &str = "COGNEVA_REGISTRY_RESTORE_ROOT";
const RESTORE_ID_ENV: &str = "COGNEVA_REGISTRY_RESTORE_ID";
const RESTORE_PREFIX_ENV: &str = "COGNEVA_REGISTRY_RESTORE_PREFIX";

const RESTORE_DEFAULT_ROOT: &str = cog_core::paths::REGISTRY_ROOT;
const RESTORE_DEFAULT_PREFIX: &str = crate::registry_backup::DEFAULT_PREFIX;
const RESTORE_MANIFEST_FORMAT: &str = crate::registry_backup::MANIFEST_FORMAT;

#[derive(Debug, Deserialize)]
struct RestoreManifest {
    format: String,
    id: String,
    claim: String,
    object_key: String,
    archive_sha256: String,
    archive_bytes: u64,
    files: u64,
    source_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ArchiveReport {
    files: u64,
    bytes: u64,
}

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "registry-restore")
        .skip(1)
        .collect();
    let id = args
        .first()
        .cloned()
        .or_else(|| std::env::var(RESTORE_ID_ENV).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or("usage: cogneva registry-restore <backup-id>")?;
    let root = env_path(RESTORE_ROOT_ENV, RESTORE_DEFAULT_ROOT);
    let prefix = env_prefix(RESTORE_PREFIX_ENV, RESTORE_DEFAULT_PREFIX);
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    backend.ensure_ready().await?;
    restore_with_backend(&root, &id, &prefix, backend).await
}

async fn restore_with_backend(
    root: &Path,
    id: &str,
    prefix: &str,
    backend: Arc<dyn cog_core::ObjectBackend>,
) -> Result<(), Box<dyn std::error::Error>> {
    let manifest_key = format!("{prefix}/{id}.json");
    let manifest_bytes = backend
        .get(&manifest_key)
        .await?
        .ok_or_else(|| format!("registry manifest {manifest_key} is missing"))?;
    let manifest: RestoreManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("registry manifest {manifest_key}: {error}"))?;

    if manifest.format != RESTORE_MANIFEST_FORMAT {
        return Err(format!(
            "registry manifest {manifest_key} has format {:?}; expected {RESTORE_MANIFEST_FORMAT}",
            manifest.format
        )
        .into());
    }
    if manifest.id != id {
        return Err(format!(
            "registry manifest {manifest_key} names id {:?}; requested {id}",
            manifest.id
        )
        .into());
    }
    let expected_key = format!("{prefix}/{id}.tar.zst");
    if manifest.object_key != expected_key {
        return Err(format!(
            "registry manifest {manifest_key} names object {:?}; expected {expected_key}",
            manifest.object_key
        )
        .into());
    }

    let archive = backend
        .get(&expected_key)
        .await?
        .ok_or_else(|| format!("registry archive {expected_key} is missing"))?;
    if archive.len() as u64 != manifest.archive_bytes {
        return Err(format!(
            "registry archive {expected_key} is {} bytes; manifest says {}",
            archive.len(),
            manifest.archive_bytes
        )
        .into());
    }
    let archive_sha256 = crate::put_object::sha256_hex(&archive);
    if archive_sha256 != manifest.archive_sha256.to_lowercase() {
        return Err(format!(
            "registry archive {expected_key} has sha256 {archive_sha256}; manifest says {}",
            manifest.archive_sha256
        )
        .into());
    }

    let report = inspect_archive(&archive)?;
    if report.files != manifest.files || report.bytes != manifest.source_bytes {
        return Err(format!(
            "registry archive {expected_key} holds {} files / {} bytes; manifest says {} files / {} bytes",
            report.files, report.bytes, manifest.files, manifest.source_bytes
        )
        .into());
    }

    ensure_empty_dir(root)?;
    if let Err(error) = extract_archive(&archive, root) {
        let cleanup = clear_dir(root);
        return Err(match cleanup {
            Ok(()) => error.to_string().into(),
            Err(cleanup) => {
                format!("{error}; cleanup of {} failed: {cleanup}", root.display()).into()
            }
        });
    }
    let restored = measure_tree(root)?;
    if restored != report {
        let cleanup = clear_dir(root);
        let mismatch = format!(
            "registry restore into {} measured {} files / {} bytes; archive says {} files / {} bytes",
            root.display(),
            restored.files,
            restored.bytes,
            report.files,
            report.bytes
        );
        return Err(match cleanup {
            Ok(()) => mismatch.into(),
            Err(cleanup) => format!("{mismatch}; cleanup failed: {cleanup}").into(),
        });
    }

    println!(
        "restored id={id} claim={} root={} sha256={archive_sha256} bytes={} files={} source_bytes={} manifest={manifest_key}",
        manifest.claim,
        root.display(),
        manifest.archive_bytes,
        report.files,
        report.bytes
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

fn env_prefix(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().trim_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn inspect_archive(archive: &[u8]) -> Result<ArchiveReport, Box<dyn std::error::Error>> {
    let decoded = decode_archive(archive)?;
    let mut entries = tar::Archive::new(decoded.as_slice());
    let mut report = ArchiveReport { files: 0, bytes: 0 };
    let mut seen = HashSet::new();
    for entry in entries.entries()? {
        let entry = entry?;
        let path = safe_relative_path(&entry.path()?)?;
        if !seen.insert(path.clone()) {
            return Err(format!(
                "registry archive contains duplicate path {}",
                path.display()
            )
            .into());
        }
        match entry.header().entry_type() {
            tar::EntryType::Directory => {}
            tar::EntryType::Regular => {
                report.files += 1;
                report.bytes = report
                    .bytes
                    .checked_add(entry.header().size()?)
                    .ok_or("registry archive source byte count overflows u64")?;
            }
            other => {
                return Err(format!(
                    "registry archive entry {} has unsupported type {:?}",
                    path.display(),
                    other
                )
                .into())
            }
        }
    }
    Ok(report)
}

fn extract_archive(archive: &[u8], root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let decoded = decode_archive(archive)?;
    let mut entries = tar::Archive::new(decoded.as_slice());
    for entry in entries.entries()? {
        let mut entry = entry?;
        let path = safe_relative_path(&entry.path()?)?;
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                fs::create_dir_all(root.join(path))?;
            }
            tar::EntryType::Regular => {
                if let Some(parent) = root.join(&path).parent() {
                    fs::create_dir_all(parent)?;
                }
                entry.unpack_in(root)?;
            }
            other => {
                return Err(format!(
                    "registry archive entry {} has unsupported type {:?}",
                    path.display(),
                    other
                )
                .into())
            }
        }
    }
    Ok(())
}

fn decode_archive(archive: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut decoded = Vec::new();
    zstd::Decoder::new(archive)?.read_to_end(&mut decoded)?;
    Ok(decoded)
}

fn safe_relative_path(path: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if path.is_absolute() {
        return Err(format!("registry archive contains absolute path {}", path.display()).into());
    }
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => safe.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(
                    format!("registry archive contains unsafe path {}", path.display()).into(),
                )
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err("registry archive contains an empty path".into());
    }
    Ok(safe)
}

fn ensure_empty_dir(root: &Path) -> io::Result<()> {
    match fs::symlink_metadata(root) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("restore target {} is not a directory", root.display()),
                ));
            }
            if fs::read_dir(root)?.next().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("restore target {} is not empty", root.display()),
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir_all(root)?,
        Err(error) => return Err(error),
    }
    Ok(())
}

fn measure_tree(root: &Path) -> io::Result<ArchiveReport> {
    fn walk(root: &Path, dir: &Path, report: &mut ArchiveReport) -> io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("restored tree holds a symlink: {}", path.display()),
                ));
            }
            if metadata.is_dir() {
                walk(root, &path, report)?;
            } else if metadata.is_file() {
                report.files += 1;
                report.bytes += metadata.len();
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "restored tree holds a non-file entry under {}: {}",
                        root.display(),
                        path.display()
                    ),
                ));
            }
        }
        Ok(())
    }

    let mut report = ArchiveReport { files: 0, bytes: 0 };
    walk(root, root, &mut report)?;
    Ok(report)
}

fn clear_dir(root: &Path) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    use cog_core::{ObjectBackend, ObjectWrite, SFResult};

    #[derive(Default, Clone)]
    struct FakeObjects {
        objects: std::sync::Arc<Mutex<HashMap<String, Vec<u8>>>>,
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

        async fn open_write(&self, _key: &str) -> SFResult<Box<dyn ObjectWrite>> {
            Err(cog_core::SFError::Config(
                "not used in restore tests".into(),
            ))
        }
    }

    fn registry_tree(root: &Path) {
        fs::create_dir_all(root.join("docker/registry/v2/blobs/sha256/aa")).unwrap();
        fs::create_dir_all(root.join("docker/registry/v2/repositories")).unwrap();
        fs::write(
            root.join("docker/registry/v2/blobs/sha256/aa/aaaa"),
            b"layer bytes",
        )
        .unwrap();
        fs::write(
            root.join("docker/registry/v2/repositories/tags"),
            b"tag link",
        )
        .unwrap();
    }

    fn archive_tree(root: &Path) -> (Vec<u8>, ArchiveReport) {
        fn append_tree<W: std::io::Write>(
            tar: &mut tar::Builder<W>,
            root: &Path,
            dir: &Path,
            report: &mut ArchiveReport,
        ) {
            let mut entries: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let path = entry.path();
                let metadata = entry.metadata().unwrap();
                let relative = path.strip_prefix(root).unwrap();
                if metadata.is_dir() {
                    let mut header = tar::Header::new_gnu();
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_size(0);
                    header.set_mode(0o644);
                    header.set_cksum();
                    tar.append_data(&mut header, relative, io::empty()).unwrap();
                    append_tree(tar, root, &path, report);
                } else {
                    let mut file = fs::File::open(&path).unwrap();
                    let mut header = tar::Header::new_gnu();
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_size(metadata.len());
                    header.set_mode(0o644);
                    header.set_cksum();
                    tar.append_data(&mut header, relative, &mut file).unwrap();
                    report.files += 1;
                    report.bytes += metadata.len();
                }
            }
        }

        let mut bytes = Vec::new();
        let encoder = zstd::Encoder::new(&mut bytes, 3).unwrap();
        let mut tar = tar::Builder::new(encoder);
        let mut report = ArchiveReport { files: 0, bytes: 0 };
        append_tree(&mut tar, root, root, &mut report);
        let encoder = tar.into_inner().unwrap();
        encoder.finish().unwrap();
        (bytes, report)
    }

    fn manifest_for(id: &str, archive: &[u8], report: ArchiveReport) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "format": RESTORE_MANIFEST_FORMAT,
            "id": id,
            "claim": "writer-claim",
            "root": "/var/lib/registry",
            "object_key": format!("registry-backups/{id}.tar.zst"),
            "uri": format!("fake://registry-backups/{id}.tar.zst"),
            "archive_sha256": crate::put_object::sha256_hex(archive),
            "archive_bytes": archive.len(),
            "files": report.files,
            "source_bytes": report.bytes,
            "created_at": "2026-12-11T08:10:00Z",
            "image": "",
            "revision": "test",
        }))
        .unwrap()
    }

    async fn put_backup(objects: &FakeObjects, id: &str, archive: &[u8], report: ArchiveReport) {
        objects
            .put(&format!("registry-backups/{id}.tar.zst"), archive)
            .await
            .unwrap();
        objects
            .put(
                &format!("registry-backups/{id}.json"),
                &manifest_for(id, archive, report),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_restore_rebuilds_the_original_tree() {
        let source = tempfile::tempdir().unwrap();
        registry_tree(source.path());
        let (archive, report) = archive_tree(source.path());
        let objects = FakeObjects::default();
        put_backup(&objects, "job-1", &archive, report).await;
        let target = tempfile::tempdir().unwrap();

        restore_with_backend(
            target.path(),
            "job-1",
            "registry-backups",
            std::sync::Arc::new(objects),
        )
        .await
        .unwrap();

        assert_eq!(
            fs::read(
                target
                    .path()
                    .join("docker/registry/v2/blobs/sha256/aa/aaaa")
            )
            .unwrap(),
            b"layer bytes"
        );
        assert_eq!(
            fs::read(target.path().join("docker/registry/v2/repositories/tags")).unwrap(),
            b"tag link"
        );
    }

    #[tokio::test]
    async fn a_digest_mismatch_fails_before_writing() {
        let source = tempfile::tempdir().unwrap();
        registry_tree(source.path());
        let (archive, report) = archive_tree(source.path());
        let objects = FakeObjects::default();
        put_backup(&objects, "job-1", &archive, report).await;
        let manifest_key = "registry-backups/job-1.json";
        let mut manifest: serde_json::Value =
            serde_json::from_slice(objects.objects.lock().unwrap().get(manifest_key).unwrap())
                .unwrap();
        manifest["archive_sha256"] = serde_json::json!("00".repeat(32));
        objects
            .put(manifest_key, &serde_json::to_vec(&manifest).unwrap())
            .await
            .unwrap();
        let target = tempfile::tempdir().unwrap();

        let error = restore_with_backend(
            target.path(),
            "job-1",
            "registry-backups",
            std::sync::Arc::new(objects),
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("sha256"));
        assert!(fs::read_dir(target.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn a_path_traversal_entry_is_rejected_before_anything_lands() {
        let mut archive = Vec::new();
        {
            let encoder = zstd::Encoder::new(&mut archive, 3).unwrap();
            let mut tar = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(4);
            header.set_mode(0o644);
            header.set_path("escape").unwrap();
            header.as_mut_bytes()[..9].copy_from_slice(b"../escape");
            header.set_cksum();
            tar.append(&header, &b"evil"[..]).unwrap();
            let encoder = tar.into_inner().unwrap();
            encoder.finish().unwrap();
        }
        let report = ArchiveReport { files: 1, bytes: 4 };
        let objects = FakeObjects::default();
        put_backup(&objects, "job-1", &archive, report).await;
        let target = tempfile::tempdir().unwrap();

        let error = restore_with_backend(
            target.path(),
            "job-1",
            "registry-backups",
            std::sync::Arc::new(objects),
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("unsafe path"));
        assert!(fs::read_dir(target.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn a_file_count_mismatch_fails_before_writing() {
        let source = tempfile::tempdir().unwrap();
        registry_tree(source.path());
        let (archive, report) = archive_tree(source.path());
        let objects = FakeObjects::default();
        put_backup(
            &objects,
            "job-1",
            &archive,
            ArchiveReport {
                files: report.files + 1,
                bytes: report.bytes,
            },
        )
        .await;
        let target = tempfile::tempdir().unwrap();

        let error = restore_with_backend(
            target.path(),
            "job-1",
            "registry-backups",
            std::sync::Arc::new(objects),
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("manifest says"));
        assert!(fs::read_dir(target.path()).unwrap().next().is_none());
    }
}
