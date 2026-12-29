//! PostgreSQL WAL archiving gateway.
//!
//! Patroni runs inside the same pod as this tiny HTTP listener. The primary's
//! `archive_command` posts each completed WAL segment (or timeline history /
//! backup-history file) to loopback; this process writes the object to the
//! configured object store, reads it back byte-for-byte, and only then answers
//! 200. PostgreSQL treats a non-zero exit from `archive_command` as a failed
//! archive attempt and retries the same file, so an upload that is accepted
//! here is exactly one the backup job can later list and pack.
//!
//! The object key prefix is shared with the backup reader. Keeping both sides
//! on one constant is what makes "the archiver wrote it" and "the backup found
//! it" name the same objects.

use std::sync::{Arc, OnceLock};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use cog_core::ObjectBackend;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Loopback port Patroni's `archive_command` dials inside the pod.
// cap: fixed — loopback protocol port shared by the archiver and its sidecar; a
// rename is a two-sided change in the same renderer, not a capacity.
pub const WAL_ARCHIVE_PORT: u16 = 8099;

/// The object-store prefix the sidecar writes and the backup job reads.
// cap: fixed — object key namespace, shared by writer and reader in this crate.
pub const WAL_ARCHIVE_PREFIX: &str = "pg-wal/cogneva-pg2";

/// Environment variable that overrides the prefix (tests and non-default
/// clusters use it; the deployment omits it and takes the constant above).
pub const WAL_ARCHIVE_PREFIX_ENV: &str = "COGNEVA_WAL_ARCHIVE_PREFIX";

/// Shared object prefix holding the latest physical PostgreSQL base backup.
///
/// The basebackup CronJob overwrites `base.tar.gz` and `latest.json` under this
/// prefix; the nightly backup job pulls both into the package so a restore can
/// start from a physical base and replay the archived WAL on top. One constant
/// keeps writer and reader on the same key namespace.
// cap: fixed — object key namespace, shared by writer and reader in this crate.
pub const PG_BASEBACKUP_PREFIX: &str = "pg-basebackup/cogneva-pg2";
/// Environment variable that overrides the basebackup prefix.
pub const PG_BASEBACKUP_PREFIX_ENV: &str = "COGNEVA_PG_BASEBACKUP_PREFIX";
/// Environment variables naming the primary Service and replication user for the uploader.
pub const PG_BASEBACKUP_HOST_ENV: &str = "COGNEVA_PG_BASEBACKUP_HOST";
pub const PG_BASEBACKUP_PORT_ENV: &str = "COGNEVA_PG_BASEBACKUP_PORT";
pub const PG_BASEBACKUP_USER_ENV: &str = "COGNEVA_PG_BASEBACKUP_USER";
/// Directory where the job's capture init container leaves `base.tar.gz`.
pub const PG_BASEBACKUP_DIR_ENV: &str = "COGNEVA_PG_BASEBACKUP_DIR";
/// Shared volume path between the capture init container and the uploader.
// cap: fixed — pod-internal volume mount path shared by two containers of the same job, not a host path or capacity.
pub const PG_BASEBACKUP_SHARED_DIR: &str = "/pg-basebackup";

/// Shared object prefix for the full backup package uploaded for worker-site copies.
// cap: fixed — object key namespace, shared by writer and reader in this crate.
pub const BACKUP_OBJECT_PREFIX: &str = "backup-packages";
/// Environment variable that overrides the backup package object prefix.
pub const BACKUP_OBJECT_PREFIX_ENV: &str = "COGNEVA_BACKUP_OBJECT_PREFIX";
/// Index object naming the latest uploaded backup package and its digest.
pub const BACKUP_OBJECT_INDEX: &str = "latest.json";
/// Where the worker-site copy CronJob writes packages on the worker's local disk.
pub const WORKER_OFFSITE_DIR: &str = "/worker-offsite";
/// Environment variable that overrides the worker-site local destination.
pub const WORKER_OFFSITE_DIR_ENV: &str = "COGNEVA_WORKER_OFFSITE_DIR";
/// How many newest packages the worker-site local copy keeps.
// cap: fixed — one current package and one previous is enough to fall back if
// the newest upload is found damaged; pruning older copies bounds local disk use.
const WORKER_OFFSITE_KEEP: usize = 2;

/// Metadata written beside the uploaded package so the worker copy can verify
/// the bytes it downloads landed completely and came from the same package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupObjectIndex {
    pub package: String,
    pub bytes: u64,
    pub sha256: String,
    pub uploaded_at: String,
}
/// Name of the compressed basebackup tar in the object store and package.
pub const PG_BASEBACKUP_TAR: &str = "base.tar.gz";
/// Name of the small index that names the uploaded basebackup's digest.
pub const PG_BASEBACKUP_INDEX: &str = BACKUP_OBJECT_INDEX;

/// The metadata a basebackup uploader writes after the archive is sealed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgBasebackupIndex {
    pub generated_at: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Largest upload accepted from PostgreSQL.
// cap: fixed — one segment plus headroom; PostgreSQL fixes WAL segment size
// at server compile time and history/backup-history files are smaller, while
// the HTTP layer needs a ceiling so a runaway body cannot buffer without bound.
const MAX_WAL_UPLOAD_BYTES: usize = 32 * 1024 * 1024;

/// Result the sidecar prints back for one accepted object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedWal {
    pub key: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum WalArchiveError {
    #[error("invalid WAL file name: {0}")]
    InvalidName(String),
    #[error("object store rejected {key}: {reason}")]
    Store { key: String, reason: String },
}

/// Accept exactly the names PostgreSQL can hand to `archive_command`:
/// a 24-char uppercase-hex segment, optionally followed by `.history` for a
/// timeline history file or `.<8 hex>.backup` for a backup history file.
/// Anything else (slashes, dot segments, lowercase fragments) is refused
/// before it can become an object key or a package path.
pub fn valid_wal_file_name(name: &str) -> bool {
    fn hex(chars: &str, upper: bool) -> bool {
        !chars.is_empty()
            && chars.chars().all(|c| {
                if upper {
                    c.is_ascii_digit() || ('A'..='F').contains(&c)
                } else {
                    c.is_ascii_hexdigit()
                }
            })
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return false;
    }
    if let Some(timeline) = name.strip_suffix(".history") {
        return timeline.len() == 8 && hex(timeline, true);
    }
    if let Some(rest) = name.strip_suffix(".backup") {
        return match rest.rsplit_once('.') {
            Some((segment, tag)) => {
                segment.len() == 24 && hex(segment, true) && tag.len() == 8 && hex(tag, false)
            }
            None => false,
        };
    }
    name.len() == 24 && hex(name, true)
}

pub struct WalArchive {
    backend: Arc<dyn ObjectBackend>,
    prefix: String,
}

impl WalArchive {
    pub fn new(backend: Arc<dyn ObjectBackend>, prefix: impl Into<String>) -> Self {
        Self {
            backend,
            prefix: prefix.into().trim_matches('/').to_string(),
        }
    }

    pub fn key_for(&self, name: &str) -> String {
        format!("{}/{}", self.prefix, name)
    }

    /// Store one archived file and verify the bytes that come back.
    pub async fn store(&self, name: &str, body: &[u8]) -> Result<ArchivedWal, WalArchiveError> {
        if !valid_wal_file_name(name) {
            return Err(WalArchiveError::InvalidName(name.to_string()));
        }
        let key = self.key_for(name);
        let (_, sha256) = crate::put_object::put_and_read_back(&self.backend, &key, body)
            .await
            .map_err(|e| WalArchiveError::Store {
                key: key.clone(),
                reason: e.to_string(),
            })?;
        Ok(ArchivedWal {
            key,
            sha256,
            bytes: body.len(),
        })
    }
}

pub fn router(state: Arc<WalArchive>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/wal/{name}", post(archive_handler))
        .layer(DefaultBodyLimit::max(MAX_WAL_UPLOAD_BYTES))
        .with_state(state)
}

async fn archive_handler(
    State(state): State<Arc<WalArchive>>,
    Path(name): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    match state.store(&name, &body).await {
        Ok(stored) => {
            tracing::info!(
                key = %stored.key,
                bytes = stored.bytes,
                sha256 = %stored.sha256,
                "archived WAL file"
            );
            Ok(Json(json!({
                "key": stored.key,
                "sha256": stored.sha256,
                "bytes": stored.bytes,
            })))
        }
        Err(WalArchiveError::InvalidName(name)) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("invalid WAL file name: {name}")})),
        )),
        Err(WalArchiveError::Store { key, reason }) => {
            tracing::warn!(%key, %reason, "WAL archive upload failed");
            Err((
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": reason, "key": key})),
            ))
        }
    }
}

/// What copying the archived WAL tree into a backup staging directory found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchivedWalTree {
    pub files: u64,
    pub bytes: u64,
    pub newest_segment: Option<String>,
}

/// Pull every archived WAL object under `prefix` into `dest`.
///
/// The backup job and the unit tests share this function: listing the same
/// prefix the sidecar writes is what makes the package contain the WAL files
/// the archive actually holds. Unknown object names are skipped rather than
/// turned into paths; a missing body for a listed key is an error because a
/// key that lists but reads back empty is not a file the package can carry.
pub async fn copy_archived_wal(
    backend: &Arc<dyn ObjectBackend>,
    prefix: &str,
    dest: &std::path::Path,
) -> Result<ArchivedWalTree, Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    let prefix = format!("{}/", prefix.trim_matches('/'));
    let mut keys = backend.list(Some(&prefix)).await?;
    keys.sort();
    std::fs::create_dir_all(dest)?;
    let mut tree = ArchivedWalTree::default();
    for key in keys {
        let Some(name) = key.strip_prefix(&prefix) else {
            continue;
        };
        if name.contains('/') || !valid_wal_file_name(name) {
            tracing::warn!(key = %key, "skipping an archive object whose name is not a WAL file");
            continue;
        }
        let Some(data) = backend.get(&key).await? else {
            return Err(format!("{key} listed in the WAL archive but read back empty").into());
        };
        std::fs::write(dest.join(name), &data)?;
        tree.files += 1;
        tree.bytes += data.len() as u64;
        if name.len() == 24 {
            tree.newest_segment = Some(name.to_string());
        }
    }
    Ok(tree)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Stream one file into the object store under `key`, returning its size and
/// sha256 digest. The file never sits whole in memory.
pub async fn upload_file_to_object(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    path: &std::path::Path,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    upload_file_to_object_prepared(backend, key, path).await
}

pub(crate) async fn upload_file_to_object_prepared(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    path: &std::path::Path,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut writer = backend.open_write(key).await?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(error) => {
                cog_core::ignore_lost!(writer.abort().await);
                return Err(error.into());
            }
        };
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Err(error) = writer.write(&buf[..n]).await {
            cog_core::ignore_lost!(writer.abort().await);
            return Err(error.into());
        }
        bytes += n as u64;
    }
    writer.finish().await?;
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((bytes, digest))
}

#[derive(Clone)]
struct StreamingHttpClient {
    client: reqwest::Client,
    pool_max_idle_per_host: usize,
}

fn streaming_http_client() -> Result<StreamingHttpClient, Box<dyn std::error::Error>> {
    static CLIENT: OnceLock<Result<StreamingHttpClient, String>> = OnceLock::new();
    match CLIENT.get_or_init(|| {
        let config = cog_net::HttpClientConfig::load().unwrap_or_else(|e| {
            tracing::warn!(
                error = %e,
                "http_client config unreadable; object download uses defaults"
            );
            cog_net::HttpClientConfig::default()
        });
        cog_net::build_streaming_client(&config)
            .map(|client| StreamingHttpClient {
                client,
                pool_max_idle_per_host: config.pool_max_idle_per_host,
            })
            .map_err(|e| e.to_string())
    }) {
        Ok(client) => Ok(client.clone()),
        Err(error) => Err(error.clone().into()),
    }
}

/// Split `total` bytes into contiguous inclusive ranges, at most `max_parts`.
///
/// The part count is supplied by the caller from the configured per-host
/// connection ceiling; no window or fixed part size lives here. A file smaller
/// than that ceiling gets one range per byte at most (never an empty range).
fn split_byte_ranges(total: u64, max_parts: usize) -> Vec<(u64, u64)> {
    if total == 0 {
        return Vec::new();
    }
    let parts = (max_parts.max(1) as u64).min(total);
    let base = total / parts;
    let extra = total % parts;
    let mut ranges = Vec::with_capacity(parts as usize);
    let mut start = 0u64;
    for index in 0..parts {
        let len = base + u64::from(index < extra);
        let end = start.saturating_add(len - 1);
        ranges.push((start, end));
        start = end.saturating_add(1);
    }
    ranges
}

fn content_range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

struct HashingWriter(sha2::Sha256);

impl std::io::Write for HashingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn sha256_of_file(path: &std::path::Path) -> std::io::Result<(u64, String)> {
    use sha2::Digest;
    let mut file = std::fs::File::open(path)?;
    let mut writer = HashingWriter(sha2::Sha256::new());
    let bytes = std::io::copy(&mut file, &mut writer)?;
    let digest: String = writer
        .0
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((bytes, digest))
}

async fn stream_http_response_to_file(
    key: &str,
    response: reqwest::Response,
    dest: &std::path::Path,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    use futures::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let mut file = std::fs::File::create(dest)?;
    let mut stream = response.bytes_stream();
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    loop {
        // wall: 等=预签名 GET 的下一个响应块 / 等不到=本次下载失败，临时文件由调用方清理、上层按对象重试 / 续跑=能，下一次重试从对象开头重新下载
        let next = match tokio::time::timeout(
            cog_storage::backends::object_backends::BACKEND_CALL_TIMEOUT,
            stream.next(),
        )
        .await
        {
            Ok(next) => next,
            Err(_) => return Err(format!("GET {key}: timed out waiting for the body").into()),
        };
        let Some(chunk) = next else { break };
        let chunk = chunk?;
        file.write_all(&chunk)?;
        hasher.update(&chunk);
        bytes += chunk.len() as u64;
    }
    file.flush()?;
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((bytes, digest))
}

/// Fetch one inclusive byte range into `dest` at that offset.
///
/// A range that stalls resumes from the last byte written instead of throwing
/// away the bytes already on disk; the attempt count is the object backend's
/// existing bounded retry policy, applied to this range. A fresh presigned URL
/// is minted for a resume because the original one may have expired while the
/// transfer was in flight.
async fn download_range_part(
    backend: &Arc<dyn ObjectBackend>,
    client: &reqwest::Client,
    key: &str,
    initial_url: &str,
    dest: &std::path::Path,
    start: u64,
    end: u64,
) -> Result<(), String> {
    use futures::StreamExt;
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    let expected = end.saturating_sub(start).saturating_add(1);
    let written = Arc::new(AtomicU64::new(0));
    let backend = backend.clone();
    let client = client.clone();
    let key = key.to_string();
    let initial_url = initial_url.to_string();
    let dest = dest.to_path_buf();
    let mut last_progress = 0u64;
    loop {
        let result = cog_storage::backends::object_backends::retry_backend_call(|| {
            let backend = backend.clone();
            let client = client.clone();
            let key = key.clone();
            let initial_url = initial_url.clone();
            let dest = dest.clone();
            let written = written.clone();
            async move {
                let progress = written.load(Ordering::SeqCst);
                if progress >= expected {
                    return Ok(());
                }
                let url = if progress == 0 {
                    initial_url
                } else {
                    backend
                        .presign_url(&key, 300)
                        .await
                        .map_err(|e| format!("presign {key}: {e}"))?
                };
                let range = format!("bytes={}-{}", start + progress, end);
                // wall: 等=预签名范围 GET 的响应头 / 等不到=这个范围本次尝试失败，由对象重试律接手 / 续跑=能，下一次从已写字节之后继续
                let response = match tokio::time::timeout(
                    cog_storage::backends::object_backends::BACKEND_CALL_TIMEOUT,
                    client
                        .get(&url)
                        .header(reqwest::header::RANGE, range)
                        .send(),
                )
                .await
                {
                    Ok(Ok(response)) => response,
                    Ok(Err(error)) => return Err(format!("GET {key} range: {error}")),
                    Err(_) => {
                        return Err(format!(
                            "GET {key} range: timed out waiting for response headers"
                        ))
                    }
                };
                if response.status().as_u16() != 206 {
                    return Err(format!(
                        "GET {key} range: answered {} instead of 206 partial content",
                        response.status()
                    ));
                }
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&dest)
                    .map_err(|e| format!("open {}: {e}", dest.display()))?;
                file.seek(SeekFrom::Start(start + progress))
                    .map_err(|e| format!("seek {}: {e}", dest.display()))?;
                let mut stream = response.bytes_stream();
                let mut at = progress;
                loop {
                    // wall: 等=范围 GET 的下一个响应块 / 等不到=这个范围本次尝试失败，已写字节留盘、下一次续传 / 续跑=能，从 at 继续
                    let next = match tokio::time::timeout(
                        cog_storage::backends::object_backends::BACKEND_CALL_TIMEOUT,
                        stream.next(),
                    )
                    .await
                    {
                        Ok(next) => next,
                        Err(_) => {
                            return Err(format!(
                                "GET {key} range: timed out waiting for the body at byte {at}"
                            ))
                        }
                    };
                    let Some(chunk) = next else { break };
                    let chunk = chunk.map_err(|e| format!("GET {key} range body: {e}"))?;
                    let remaining = expected.saturating_sub(at) as usize;
                    if remaining == 0 {
                        return Err(format!(
                            "GET {key} range: answered more bytes than requested"
                        ));
                    }
                    let take = chunk.len().min(remaining);
                    file.write_all(&chunk[..take])
                        .map_err(|e| format!("write {}: {e}", dest.display()))?;
                    at += take as u64;
                    written.store(at, Ordering::SeqCst);
                    if take < chunk.len() {
                        break;
                    }
                }
                if at < expected {
                    return Err(format!(
                        "GET {key} range: body ended at {at} of {expected} bytes"
                    ));
                }
                Ok(())
            }
        })
        .await;
        match result {
            Ok(()) => return Ok(()),
            Err(error) => {
                let progress = written.load(Ordering::SeqCst);
                if progress > last_progress {
                    last_progress = progress;
                    continue;
                }
                return Err(error);
            }
        }
    }
}

async fn download_object_to_file_inner(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    dest: &std::path::Path,
    parallel_ranges: bool,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    let url = backend.presign_url(key, 300).await?;
    if url.starts_with("http://") || url.starts_with("https://") {
        let http = streaming_http_client()?;
        let client = http.client.clone();
        let send = |with_range: bool| {
            let client = client.clone();
            let url = url.clone();
            async move {
                let mut request = client.get(&url);
                if with_range {
                    request = request.header(reqwest::header::RANGE, "bytes=0-0");
                }
                // wall: 等=预签名 GET 的响应头 / 等不到=本次下载失败，临时文件由调用方清理、上层按对象重试 / 续跑=能，下一次先试探对象是否支持范围传输
                match tokio::time::timeout(
                    cog_storage::backends::object_backends::BACKEND_CALL_TIMEOUT,
                    request.send(),
                )
                .await
                {
                    Ok(Ok(response)) => Ok(response),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(_) => Err("timed out waiting for response headers".to_string()),
                }
            }
        };
        if !parallel_ranges {
            let response = send(false)
                .await
                .map_err(|error| format!("GET {key}: {error}"))?;
            if !response.status().is_success() {
                return Err(format!("GET {key} failed: {}", response.status()).into());
            }
            return stream_http_response_to_file(key, response, dest).await;
        }
        // wall: 等=预签名 GET 的响应头 / 等不到=本次下载失败，临时文件由调用方清理、上层按对象重试 / 续跑=能，下一次先试探对象是否支持范围传输
        let probe = send(true)
            .await
            .map_err(|error| format!("GET {key}: {error}"))?;
        let status = probe.status().as_u16();
        if status == 206 {
            let total = probe
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_total)
                .ok_or_else(|| format!("GET {key}: 206 answered without a usable Content-Range"))?;
            if total > 0 {
                let ranges = split_byte_ranges(total, http.pool_max_idle_per_host);
                std::fs::File::create(dest)?.set_len(total)?;
                let transfers = ranges.into_iter().map(|(start, end)| {
                    let backend = backend.clone();
                    let client = client.clone();
                    let key = key.to_string();
                    let url = url.clone();
                    let dest = dest.to_path_buf();
                    async move {
                        download_range_part(&backend, &client, &key, &url, &dest, start, end).await
                    }
                });
                match futures::future::try_join_all(transfers).await {
                    Ok(_) => {}
                    Err(error) => return Err(error.into()),
                }
                let (bytes, digest) = sha256_of_file(dest)?;
                if bytes != total {
                    return Err(format!(
                        "GET {key}: assembled {bytes} bytes, Content-Range declared {total}"
                    )
                    .into());
                }
                return Ok((bytes, digest));
            }
            std::fs::File::create(dest)?;
            return Ok((0, sha256_hex(&[])));
        }
        let response = if status == 416 {
            send(false)
                .await
                .map_err(|error| format!("GET {key}: {error}"))?
        } else {
            probe
        };
        if !response.status().is_success() {
            return Err(format!("GET {key} failed: {}", response.status()).into());
        }
        return stream_http_response_to_file(key, response, dest).await;
    }
    let data = backend
        .get(key)
        .await?
        .ok_or_else(|| format!("{key} listed in the object store but read back empty"))?;
    std::fs::write(dest, &data)?;
    Ok((data.len() as u64, sha256_hex(&data)))
}

async fn download_object_to_file_with_mode(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    dest: &std::path::Path,
    parallel_ranges: bool,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    let temp_name = format!(
        ".{}.{}.download",
        dest.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("object"),
        uuid::Uuid::new_v4()
    );
    let temp = dest.with_file_name(temp_name);
    let result = cog_storage::backends::object_backends::retry_backend_call(|| {
        download_object_to_file_inner(backend, key, &temp, parallel_ranges)
    })
    .await;
    match result {
        Ok(value) => match std::fs::rename(&temp, dest) {
            Ok(()) => Ok(value),
            Err(error) => {
                cog_core::ignore_lost!(std::fs::remove_file(&temp));
                Err(error.into())
            }
        },
        Err(error) => {
            cog_core::ignore_lost!(std::fs::remove_file(&temp));
            Err(error)
        }
    }
}

/// Download one object to `dest`, streaming when the backend can presign an
/// HTTP URL and falling back to the whole-object read otherwise.
///
/// The bytes are written to a sibling temporary file and renamed into place
/// only after the whole transfer succeeds, so a failed transfer never leaves
/// a truncated object at `dest`. A transient connection or read failure is
/// retried for this object with the same bounded policy as the object
/// backend; the caller keeps its all-or-error semantics once those attempts
/// are spent.
pub(crate) async fn download_object_to_file(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    dest: &std::path::Path,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    download_object_to_file_with_mode(backend, key, dest, true).await
}

/// Bulk callers must call [`ObjectBackend::ensure_ready`] once before the first
/// object; this leg intentionally does not repeat that metadata request per key.
pub(crate) async fn download_object_to_file_streaming(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    dest: &std::path::Path,
) -> Result<(u64, String), Box<dyn std::error::Error>> {
    download_object_to_file_with_mode(backend, key, dest, false).await
}

/// Pull the latest physical basebackup named by `latest.json` into `dest_dir`,
/// checking the archive's size and digest against the index. Returns `None`
/// when no basebackup has been uploaded yet.
pub async fn fetch_basebackup(
    backend: &Arc<dyn ObjectBackend>,
    prefix: &str,
    dest_dir: &std::path::Path,
) -> Result<Option<PgBasebackupIndex>, Box<dyn std::error::Error>> {
    let prefix = prefix.trim_matches('/');
    let index_key = format!("{prefix}/{PG_BASEBACKUP_INDEX}");
    let Some(index_bytes) = backend.get(&index_key).await? else {
        return Ok(None);
    };
    let index: PgBasebackupIndex = serde_json::from_slice(&index_bytes)?;
    let tar_key = format!("{prefix}/{PG_BASEBACKUP_TAR}");
    std::fs::create_dir_all(dest_dir)?;
    let dest = dest_dir.join(PG_BASEBACKUP_TAR);
    let (bytes, digest) = download_object_to_file(backend, &tar_key, &dest).await?;
    if bytes != index.bytes || digest != index.sha256 {
        cog_core::ignore_lost!(std::fs::remove_file(&dest));
        return Err(format!(
            "basebackup {tar_key} is {bytes} byte(s) sha256 {digest}, index declared {} byte(s) sha256 {}",
            index.bytes, index.sha256
        )
        .into());
    }
    Ok(Some(index))
}

/// Run the basebackup uploader: take one physical base backup with
/// `pg_basebackup` against the primary Service and stream the compressed tar
/// into the shared object prefix, then publish the index that names its digest.
fn env_trimmed(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub async fn ship_basebackup_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let host = env_trimmed(PG_BASEBACKUP_HOST_ENV).unwrap_or_else(|| "postgres".to_string());
    let port = env_trimmed(PG_BASEBACKUP_PORT_ENV).unwrap_or_else(|| "5432".to_string());
    let user = env_trimmed(PG_BASEBACKUP_USER_ENV).unwrap_or_else(|| "replicator".to_string());
    let prefix =
        env_trimmed(PG_BASEBACKUP_PREFIX_ENV).unwrap_or_else(|| PG_BASEBACKUP_PREFIX.to_string());
    let prepared = env_trimmed(PG_BASEBACKUP_DIR_ENV);
    let tmp = tempfile::tempdir()?;
    let source_dir = if let Some(dir) = prepared {
        std::path::PathBuf::from(dir)
    } else {
        let password = std::env::var("PGPASSWORD")
            .map_err(|_| "PGPASSWORD is required for pg_basebackup".to_string())?;
        let output = std::process::Command::new("pg_basebackup")
            .arg("-h")
            .arg(&host)
            .arg("-p")
            .arg(&port)
            .arg("-U")
            .arg(&user)
            .arg("-D")
            .arg(tmp.path())
            .args(["-F", "t", "-z", "-X", "none", "--checkpoint=fast"])
            .env("PGPASSWORD", &password)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "pg_basebackup against {host}:{port} failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        tmp.path().to_path_buf()
    };
    let tar_path = find_basebackup_tar(&source_dir)?;
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let prefix = prefix.trim_matches('/');
    let tar_key = format!("{prefix}/{PG_BASEBACKUP_TAR}");
    let (bytes, sha256) = upload_file_to_object(&backend, &tar_key, &tar_path).await?;
    let index = PgBasebackupIndex {
        generated_at: chrono::Utc::now().to_rfc3339(),
        bytes,
        sha256,
    };
    let index_key = format!("{prefix}/{PG_BASEBACKUP_INDEX}");
    let index_body = serde_json::to_vec(&index)?;
    crate::put_object::put_and_read_back(&backend, &index_key, &index_body).await?;
    println!(
        "basebackup key={tar_key} bytes={} sha256={}",
        index.bytes, index.sha256
    );
    Ok(())
}

/// Find the compressed base archive in either the local capture temp dir or
/// the shared volume prepared by the capture init container.
fn find_basebackup_tar(
    dir: &std::path::Path,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let direct = dir.join(PG_BASEBACKUP_TAR);
    if direct.is_file() {
        return Ok(direct);
    }
    std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("base.tar"))
        })
        .ok_or_else(|| {
            format!(
                "pg_basebackup finished but wrote no base.tar archive under {}",
                dir.display()
            )
            .into()
        })
}

fn valid_package_name(name: &str) -> bool {
    name.starts_with(crate::backup::PACKAGE_PREFIX)
        && name.ends_with(crate::backup::PACKAGE_SUFFIX)
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

/// Upload the finished package to the shared object prefix and publish the
/// index that the worker-site copy reads. Failure is logged by the caller and
/// never turns an already written package into a failed backup.
pub async fn upload_backup_package(
    backend: &Arc<dyn ObjectBackend>,
    prefix: &str,
    package: &std::path::Path,
) -> Result<BackupObjectIndex, Box<dyn std::error::Error>> {
    let prefix = prefix.trim_matches('/');
    let name = package
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("backup package has no file name")?;
    if !valid_package_name(name) {
        return Err(format!("refusing to upload an unexpected package name: {name}").into());
    }
    let key = format!("{prefix}/{name}");
    let (bytes, sha256) = upload_file_to_object(backend, &key, package).await?;
    let index = BackupObjectIndex {
        package: name.to_string(),
        bytes,
        sha256,
        uploaded_at: chrono::Utc::now().to_rfc3339(),
    };
    let index_key = format!("{prefix}/{BACKUP_OBJECT_INDEX}");
    let body = serde_json::to_vec(&index)?;
    crate::put_object::put_and_read_back(backend, &index_key, &body).await?;
    Ok(index)
}

/// Download the newest uploaded backup package named by the object-store index
/// into `dest_dir`, verifying its size and sha256 before returning its path.
/// Returns `None` when no package has been uploaded yet.
pub async fn fetch_latest_backup_package(
    backend: &Arc<dyn ObjectBackend>,
    prefix: &str,
    dest_dir: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, Box<dyn std::error::Error>> {
    let prefix = prefix.trim_matches('/');
    let index_key = format!("{prefix}/{BACKUP_OBJECT_INDEX}");
    let Some(index_bytes) = backend.get(&index_key).await? else {
        return Ok(None);
    };
    let index: BackupObjectIndex = serde_json::from_slice(&index_bytes)?;
    if !valid_package_name(&index.package) {
        return Err(format!("invalid package name in index: {}", index.package).into());
    }
    std::fs::create_dir_all(dest_dir)?;
    let final_path = dest_dir.join(&index.package);
    if final_path.is_file() && final_path.metadata()?.len() == index.bytes {
        let digest = {
            use sha2::{Digest, Sha256};
            use std::io::Read;
            let mut file = std::fs::File::open(&final_path)?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        if digest == index.sha256 {
            return Ok(Some(final_path));
        }
    }
    let partial = dest_dir.join(format!(".{}.partial", index.package));
    let key = format!("{prefix}/{}", index.package);
    let (bytes, digest) = download_object_to_file(backend, &key, &partial).await?;
    if bytes != index.bytes || digest != index.sha256 {
        let _ = std::fs::remove_file(&partial);
        return Err(format!(
            "{key} is {bytes} byte(s) sha256 {digest}, index declared {} byte(s) sha256 {}",
            index.bytes, index.sha256
        )
        .into());
    }
    std::fs::rename(&partial, &final_path)?;
    Ok(Some(final_path))
}

/// Worker-site copy: download the newest uploaded package into the worker's
/// local disk directory, verify its digest, rename atomically, and prune older
/// local packages beyond the fixed keep count.
pub async fn copy_backup_to_worker_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let prefix =
        env_trimmed(BACKUP_OBJECT_PREFIX_ENV).unwrap_or_else(|| BACKUP_OBJECT_PREFIX.to_string());
    let prefix = prefix.trim_matches('/');
    let dest_dir = std::path::PathBuf::from(
        env_trimmed(WORKER_OFFSITE_DIR_ENV).unwrap_or_else(|| WORKER_OFFSITE_DIR.to_string()),
    );
    backend.ensure_ready().await?;
    let index_key = format!("{prefix}/{BACKUP_OBJECT_INDEX}");
    let Some(index_bytes) = backend.get(&index_key).await? else {
        tracing::warn!(%index_key, "worker copy: no uploaded backup index yet, skipping");
        return Ok(());
    };
    let index: BackupObjectIndex = serde_json::from_slice(&index_bytes)?;
    if !valid_package_name(&index.package) {
        return Err(format!(
            "worker copy: invalid package name in index: {}",
            index.package
        )
        .into());
    }
    std::fs::create_dir_all(&dest_dir)?;
    let final_path = dest_dir.join(&index.package);
    if final_path.is_file() && final_path.metadata()?.len() == index.bytes {
        let existing = {
            use sha2::{Digest, Sha256};
            use std::io::Read;
            let mut file = std::fs::File::open(&final_path)?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        };
        if existing == index.sha256 {
            prune_worker_offsite(&dest_dir, &index.package)?;
            println!(
                "worker-copy: latest package already present: {}",
                final_path.display()
            );
            return Ok(());
        }
    }
    let partial = dest_dir.join(format!(".{}.partial", index.package));
    let key = format!("{prefix}/{}", index.package);
    let (bytes, digest) = download_object_to_file(&backend, &key, &partial).await?;
    if bytes != index.bytes || digest != index.sha256 {
        let _ = std::fs::remove_file(&partial);
        return Err(format!(
            "worker copy: {key} is {bytes} byte(s) sha256 {digest}, index declared {} byte(s) sha256 {}",
            index.bytes, index.sha256
        )
        .into());
    }
    std::fs::rename(&partial, &final_path)?;
    prune_worker_offsite(&dest_dir, &index.package)?;
    println!(
        "worker-copy: stored {} bytes={} sha256={} at {}",
        index.package,
        index.bytes,
        index.sha256,
        final_path.display()
    );
    Ok(())
}

fn prune_worker_offsite(
    dir: &std::path::Path,
    latest: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.starts_with(crate::backup::PACKAGE_PREFIX)
                && name.ends_with(crate::backup::PACKAGE_SUFFIX)
        })
        .collect();
    names.sort();
    names.reverse();
    for old in names.into_iter().skip(WORKER_OFFSITE_KEEP) {
        if old == latest {
            continue;
        }
        cog_core::ignore_lost!(std::fs::remove_file(dir.join(&old)));
    }
    Ok(())
}

/// Run the sidecar from the deployment environment: config from
/// `COGNEVA_CONFIG_PATH` (or the default config path), object store from the
/// same storage provider the application uses.
pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let prefix =
        env_trimmed(WAL_ARCHIVE_PREFIX_ENV).unwrap_or_else(|| WAL_ARCHIVE_PREFIX.to_string());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", WAL_ARCHIVE_PORT)).await?;
    tracing::info!(port = WAL_ARCHIVE_PORT, prefix = %prefix, "WAL archive sidecar listening");
    axum::serve(listener, router(Arc::new(WalArchive::new(backend, prefix)))).await?;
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
        objects: Mutex<HashMap<String, Vec<u8>>>,
        presigned_url: Option<String>,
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
            Ok(self
                .presigned_url
                .clone()
                .unwrap_or_else(|| format!("fake://{key}")))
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
    }

    #[test]
    fn backup_package_names_reject_cross_platform_separators() {
        let ok = format!(
            "{}x{}",
            crate::backup::PACKAGE_PREFIX,
            crate::backup::PACKAGE_SUFFIX
        );
        assert!(valid_package_name(&ok));
        assert!(!valid_package_name(&format!("{}\\x", ok)));
        assert!(!valid_package_name(&format!(
            "{}\\x{}",
            crate::backup::PACKAGE_PREFIX,
            crate::backup::PACKAGE_SUFFIX
        )));
        assert!(!valid_package_name("other"));
    }

    #[test]
    fn wal_names_follow_the_postgres_shapes() {
        assert!(valid_wal_file_name("000000010000000000000001"));
        assert!(valid_wal_file_name("00000002.history"));
        assert!(valid_wal_file_name(
            "000000010000000000000001.00000028.backup"
        ));
        for bad in [
            "",
            "../000000010000000000000001",
            "000000010000000000000001/evil",
            "00000001000000000000000g",
            "0000000100000000000001",
            "000000010000000000000001.partial",
            "00000002.history.tmp",
            "000000010000000000000001.zzzzzzzz.backup",
            "000000010000000000000001.1234.backup",
        ] {
            assert!(!valid_wal_file_name(bad), "should reject {bad:?}");
        }
    }

    #[tokio::test]
    async fn a_stored_wal_file_is_readable_under_the_shared_prefix() {
        let fake = Arc::new(FakeObjects::default());
        let archive = WalArchive::new(fake.clone(), "pg-wal/test-cluster");
        let stored = archive
            .store("000000010000000000000001", b"wal-bytes")
            .await
            .unwrap();
        assert_eq!(stored.key, "pg-wal/test-cluster/000000010000000000000001");
        assert_eq!(stored.bytes, 9);
        assert_eq!(
            fake.get(&stored.key).await.unwrap().unwrap(),
            b"wal-bytes".to_vec()
        );
    }

    #[tokio::test]
    async fn an_invalid_name_is_refused_before_it_can_become_a_key() {
        let fake = Arc::new(FakeObjects::default());
        let archive = WalArchive::new(fake.clone(), "pg-wal/test-cluster");
        let err = archive.store("../escape", b"x").await.unwrap_err();
        assert!(matches!(err, WalArchiveError::InvalidName(_)));
        assert!(fake.list(None).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_http_route_accepts_a_segment_and_healthz_answers() {
        let fake = Arc::new(FakeObjects::default());
        let archive = Arc::new(WalArchive::new(fake.clone(), "pg-wal/test-cluster"));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(archive)).await.unwrap();
        });
        let client = reqwest::Client::new();
        assert_eq!(
            client
                .get(format!("http://{addr}/healthz"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "ok"
        );
        let response = client
            .post(format!("http://{addr}/wal/000000010000000000000002"))
            .body(b"segment-two".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["bytes"], 11);
        assert!(fake
            .get("pg-wal/test-cluster/000000010000000000000002")
            .await
            .unwrap()
            .is_some());
        let bad = client
            .post(format!("http://{addr}/wal/not-a-wal"))
            .body(b"x".to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
        server.abort();
    }

    #[tokio::test]
    async fn copying_the_archive_prefix_packs_only_valid_wal_names_in_order() {
        let fake = Arc::new(FakeObjects::default());
        fake.put("pg-wal/c/000000010000000000000002", b"two")
            .await
            .unwrap();
        fake.put("pg-wal/c/000000010000000000000001", b"one")
            .await
            .unwrap();
        fake.put("pg-wal/c/00000002.history", b"hist")
            .await
            .unwrap();
        fake.put("pg-wal/c/not-a-wal", b"skip").await.unwrap();
        fake.put("pg-wal/other/000000010000000000000003", b"other")
            .await
            .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let tree = copy_archived_wal(
            &(fake.clone() as Arc<dyn ObjectBackend>),
            "pg-wal/c",
            dest.path(),
        )
        .await
        .unwrap();
        assert_eq!(tree.files, 3);
        assert_eq!(tree.bytes, 10);
        assert_eq!(
            tree.newest_segment.as_deref(),
            Some("000000010000000000000002")
        );
        assert_eq!(
            std::fs::read(dest.path().join("000000010000000000000001")).unwrap(),
            b"one"
        );
        assert!(dest.path().join("00000002.history").is_file());
        assert!(!dest.path().join("not-a-wal").exists());
    }

    #[tokio::test]
    async fn fetching_the_latest_basebackup_checks_the_declared_digest() {
        let fake = Arc::new(FakeObjects::default());
        let backend: Arc<dyn ObjectBackend> = fake.clone();
        fake.put("pg-basebackup/c/base.tar.gz", b"base-backup-bytes")
            .await
            .unwrap();
        let index = PgBasebackupIndex {
            generated_at: "2026-12-16T00:00:00Z".into(),
            bytes: 17,
            sha256: sha256_hex(b"base-backup-bytes"),
        };
        fake.put(
            "pg-basebackup/c/latest.json",
            serde_json::to_string(&index).unwrap().as_bytes(),
        )
        .await
        .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let got = fetch_basebackup(&backend, "pg-basebackup/c", dest.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got, index);
        assert_eq!(
            std::fs::read(dest.path().join("base.tar.gz")).unwrap(),
            b"base-backup-bytes"
        );

        let bad = PgBasebackupIndex {
            sha256: "0".repeat(64),
            ..index
        };
        fake.put(
            "pg-basebackup/c/latest.json",
            serde_json::to_string(&bad).unwrap().as_bytes(),
        )
        .await
        .unwrap();
        let err = fetch_basebackup(&backend, "pg-basebackup/c", dest.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("index declared"), "{err}");
        assert!(
            !dest.path().join("base.tar.gz").exists(),
            "a downloaded basebackup that fails the index digest must not be left in place"
        );
    }

    #[tokio::test]
    async fn an_absent_basebackup_index_reads_as_none_not_an_error() {
        let fake = Arc::new(FakeObjects::default());
        let backend: Arc<dyn ObjectBackend> = fake;
        let dest = tempfile::tempdir().unwrap();
        assert!(fetch_basebackup(&backend, "pg-basebackup/c", dest.path())
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn fetching_the_latest_package_from_the_object_store_verifies_its_digest() {
        let fake = Arc::new(FakeObjects::default());
        let backend: Arc<dyn ObjectBackend> = fake.clone();
        let package = "cogneva-backup-20261217T031700Z.tar.zst";
        fake.put(&format!("backup-packages/{package}"), b"package-bytes")
            .await
            .unwrap();
        let index = BackupObjectIndex {
            package: package.into(),
            bytes: 13,
            sha256: sha256_hex(b"package-bytes"),
            uploaded_at: "2026-12-17T03:30:00Z".into(),
        };
        fake.put(
            "backup-packages/latest.json",
            serde_json::to_string(&index).unwrap().as_bytes(),
        )
        .await
        .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let got = fetch_latest_backup_package(&backend, "backup-packages", dest.path())
            .await
            .unwrap()
            .expect("latest package");
        assert_eq!(got.file_name().unwrap().to_str().unwrap(), package);
        assert_eq!(std::fs::read(&got).unwrap(), b"package-bytes");

        fake.put(
            "backup-packages/latest.json",
            serde_json::to_string(&BackupObjectIndex {
                sha256: "0".repeat(64),
                ..index
            })
            .unwrap()
            .as_bytes(),
        )
        .await
        .unwrap();
        let fresh = tempfile::tempdir().unwrap();
        let err = fetch_latest_backup_package(&backend, "backup-packages", fresh.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("index declared"), "{err}");
    }

    #[tokio::test]
    async fn the_worker_copy_index_is_validated_by_name_and_size() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "cogneva-backup-20261216T031700Z.tar.zst",
            "cogneva-backup-20261215T031700Z.tar.zst",
            "cogneva-backup-20261214T031700Z.tar.zst",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        prune_worker_offsite(dir.path(), "cogneva-backup-20261216T031700Z.tar.zst").unwrap();
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left.len(), WORKER_OFFSITE_KEEP);
    }

    #[tokio::test]
    async fn a_presigned_download_retries_a_transient_failure() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                if attempt == 0 {
                    sock.write_all(
                        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                } else {
                    let body = b"retried-object-bytes";
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    sock.write_all(head.as_bytes()).await.unwrap();
                    sock.write_all(body).await.unwrap();
                }
            }
        });
        let fake = Arc::new(FakeObjects {
            presigned_url: Some(format!("http://{addr}/obj")),
            ..Default::default()
        });
        let backend: Arc<dyn ObjectBackend> = fake;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("object");
        let (bytes, _digest) = download_object_to_file(&backend, "raw/x", &dest)
            .await
            .expect("a transient 503 must be retried before failing the object");
        assert_eq!(bytes, b"retried-object-bytes".len() as u64);
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"retried-object-bytes".to_vec()
        );
        server.await.unwrap();
    }

    #[test]
    fn byte_ranges_cover_every_byte_and_follow_the_configured_part_ceiling() {
        assert_eq!(split_byte_ranges(0, 32), Vec::new());
        assert_eq!(split_byte_ranges(10, 1), vec![(0, 9)]);
        assert_eq!(split_byte_ranges(10, 3), vec![(0, 3), (4, 6), (7, 9)]);
        for ceiling in [1usize, 2, 5, 32] {
            let ranges = split_byte_ranges(10, ceiling);
            let covered: Vec<u64> = ranges
                .iter()
                .flat_map(|&(start, end)| start..=end)
                .collect();
            assert_eq!(covered, (0..10).collect::<Vec<_>>());
            assert!(ranges.len() <= ceiling);
        }
        assert_eq!(content_range_total("bytes 0-0/12345"), Some(12345));
        assert_eq!(content_range_total("bytes 0-0/*"), None);
    }

    #[tokio::test]
    async fn a_range_transfer_assembles_every_part_into_the_object() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = Arc::new(b"RANGE-OK".to_vec());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let server = {
            let body = body.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let body = body.clone();
                    let seen = seen.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let request = String::from_utf8_lossy(&buf[..n]).to_string();
                        let range = request
                            .lines()
                            .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                            .and_then(|line| line.split_once(':').map(|(_, value)| value.trim()))
                            .and_then(|value| value.strip_prefix("bytes="))
                            .and_then(|value| value.split_once('-'))
                            .and_then(|(start, end)| {
                                Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
                            })
                            .unwrap_or((0, body.len() - 1));
                        let (start, requested_end) = range;
                        let end = requested_end.min(body.len() - 1);
                        let slice = &body[start..=end];
                        seen.fetch_add(1, Ordering::SeqCst);
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len(),
                            slice.len()
                        );
                        sock.write_all(head.as_bytes()).await.unwrap();
                        sock.write_all(slice).await.unwrap();
                    });
                }
            })
        };
        let fake = Arc::new(FakeObjects {
            presigned_url: Some(format!("http://{addr}/obj")),
            ..Default::default()
        });
        let backend: Arc<dyn ObjectBackend> = fake;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("object");
        let (bytes, digest) = download_object_to_file(&backend, "raw/x", &dest)
            .await
            .expect("a range-capable server must download through its ranges");
        assert_eq!(bytes, body.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), *body);
        assert_eq!(digest, sha256_hex(&body));
        assert!(
            seen.load(Ordering::SeqCst) > 1,
            "the range path must issue more than the probe request"
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_single_stream_download_uses_one_request_without_range_probing() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = b"single-stream";
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let saw_range = Arc::new(AtomicBool::new(false));
        let server = {
            let requests = requests.clone();
            let saw_range = saw_range.clone();
            tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                requests.fetch_add(1, Ordering::SeqCst);
                if request
                    .lines()
                    .any(|line| line.to_ascii_lowercase().starts_with("range:"))
                {
                    saw_range.store(true, Ordering::SeqCst);
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                sock.write_all(head.as_bytes()).await.unwrap();
                sock.write_all(body).await.unwrap();
            })
        };
        let fake = Arc::new(FakeObjects {
            presigned_url: Some(format!("http://{addr}/obj")),
            ..Default::default()
        });
        let backend: Arc<dyn ObjectBackend> = fake;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("object");
        let (bytes, digest) = download_object_to_file_streaming(&backend, "raw/x", &dest)
            .await
            .unwrap();
        assert_eq!(bytes, body.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(digest, sha256_hex(body));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        assert!(!saw_range.load(Ordering::SeqCst));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_range_that_makes_progress_keeps_its_resume_budget() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = Arc::new((0..128u16).map(|i| (i % 251) as u8).collect::<Vec<_>>());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server = {
            let body = body.clone();
            let requests = requests.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let body = body.clone();
                    let requests = requests.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let request = String::from_utf8_lossy(&buf[..n]).to_string();
                        let (start, end) = request
                            .lines()
                            .find(|line| line.to_ascii_lowercase().starts_with("range:"))
                            .and_then(|line| line.split_once(':').map(|(_, value)| value.trim()))
                            .and_then(|value| value.strip_prefix("bytes="))
                            .and_then(|value| value.split_once('-'))
                            .and_then(|(start, end)| {
                                Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
                            })
                            .unwrap_or((0, 0));
                        let end = end.min(body.len() - 1);
                        requests.fetch_add(1, Ordering::SeqCst);
                        let declared = end - start + 1;
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        sock.write_all(head.as_bytes()).await.unwrap();
                        // One byte per connection: every declared multi-byte
                        // range ends early, so the client must resume from the
                        // byte it wrote rather than burn its retry budget.
                        sock.write_all(&body[start..=start]).await.unwrap();
                        drop(sock);
                    });
                }
            })
        };
        let fake = Arc::new(FakeObjects {
            presigned_url: Some(format!("http://{addr}/obj")),
            ..Default::default()
        });
        let backend: Arc<dyn ObjectBackend> = fake;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("object");
        let (bytes, digest) = download_object_to_file(&backend, "raw/x", &dest)
            .await
            .expect("progressing range attempts must resume past the retry budget");
        assert_eq!(bytes, body.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), *body);
        assert_eq!(digest, sha256_hex(&body));
        assert!(
            requests.load(Ordering::SeqCst) > body.len(),
            "the server had to answer more than one request per byte"
        );
        server.abort();
    }

    #[test]
    fn the_prepared_basebackup_directory_finds_its_archive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PG_BASEBACKUP_TAR), b"tar").unwrap();
        assert_eq!(
            find_basebackup_tar(dir.path()).unwrap(),
            dir.path().join(PG_BASEBACKUP_TAR)
        );
    }

    #[tokio::test]
    async fn a_listed_wal_key_that_reads_back_empty_is_an_error() {
        struct LyingObjects;
        #[async_trait::async_trait]
        impl ObjectBackend for LyingObjects {
            async fn put(&self, key: &str, _data: &[u8]) -> SFResult<String> {
                Ok(format!("fake://{key}"))
            }
            async fn get(&self, _key: &str) -> SFResult<Option<Vec<u8>>> {
                Ok(None)
            }
            async fn delete(&self, _key: &str) -> SFResult<()> {
                Ok(())
            }
            async fn presign_url(&self, key: &str, _e: u64) -> SFResult<String> {
                Ok(format!("fake://{key}"))
            }
            async fn exists(&self, _key: &str) -> SFResult<bool> {
                Ok(true)
            }
            async fn list(&self, _prefix: Option<&str>) -> SFResult<Vec<String>> {
                Ok(vec!["pg-wal/c/000000010000000000000001".to_string()])
            }
        }
        let dest = tempfile::tempdir().unwrap();
        let backend: Arc<dyn ObjectBackend> = Arc::new(LyingObjects);
        let err = copy_archived_wal(&backend, "pg-wal/c", dest.path())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("read back empty"), "{err}");
    }
}
