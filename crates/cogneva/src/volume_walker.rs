//! Standalone volume footprint walker: measures a volume whose writer is not
//! this repository's code.
//!
//! Two ways to answer "how much of this volume is in use" exist, and they do not
//! agree. A process that has the volume mounted can walk it and add up what is
//! on the disk. A process that can only reach the writer over its API gets what
//! the writer says it holds — for a store, the bytes its live tags reference,
//! which is *not* what occupies the disk: a blob no tag points at any more stays
//! there, and the API cannot see it. Neither is wrong; they are different
//! quantities, and only the first one is what a claim's size means.
//!
//! This mode exists because the volume that fills up fastest here is written by
//! a third-party registry that publishes no metrics and cannot be told to, so
//! there is no process of ours in that pod to walk the mount — the walker is a
//! separate program, run as a second container that mounts the same claim. It
//! reports `cogneva_data_volume_used_bytes`, the same series every other
//! workload reports for its own mounts, because the rule that compares a volume
//! against its declared size divides that series and means exactly this
//! quantity. The API's narrower answer keeps its own name
//! (`cogneva_registry_referenced_bytes`), published from the process that asks
//! it: what the store references is what a retention policy can still reclaim,
//! and the gap between the two numbers is the mass no deletion has freed yet.
//!
//! The declaration is the same one the in-process walkers read
//! (`COGNEVA_DATA_VOLUME_MOUNTS`, `claim=path` per line), so a deployment that
//! says which volume to measure says it the same way here.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use cog_core::contract::observability::METRICS_PATH;
use cog_core::observability_text::render_raw_metrics;
use cog_core::{Observable, ShutdownSignal};
use cog_observability::data_volume::{self, DataVolumeObservable};

/// Port this mode serves on.
pub const PORT_ENV: &str = cog_core::claim_footprint::WALKER_PORT_ENV;

pub use crate::scraper_endpoint::DEFAULT_PORT;

/// Port this mode should listen on, from the environment.
pub fn port_from_env() -> u16 {
    crate::scraper_endpoint::port_from_env(PORT_ENV)
}

#[derive(Clone)]
struct WalkerState {
    observables: Arc<Vec<Arc<DataVolumeObservable>>>,
}

async fn health() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .body(Body::from("ok"))
        .expect("static response")
}

/// Every reading this process holds: the volumes it walks, plus its own
/// background loops.
///
/// A walker that stopped would leave its last measurement in place, and a volume
/// that is not growing produces the same line, so the loop census is rendered
/// next to the walk for the same reason the walk exists.
async fn metrics(State(state): State<WalkerState>) -> Response {
    let mut body = String::new();
    for observable in state.observables.iter() {
        match observable.collect_metrics("").await {
            Ok(readings) => body.push_str(&render_raw_metrics(&readings)),
            Err(e) => tracing::warn!(
                claim = %observable.claim(),
                error = %e,
                "volume footprint unavailable this scrape"
            ),
        }
    }
    let gc = registry_gc::metrics(&state.observables);
    if !gc.is_empty() {
        body.push_str(&render_raw_metrics(&gc));
    }
    let loops = cog_core::loop_health::observable();
    match loops.collect_metrics("").await {
        Ok(readings) => body.push_str(&render_raw_metrics(&readings)),
        Err(e) => tracing::warn!(error = %e, "background loop readings unavailable this scrape"),
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; version=0.0.4")
        .body(Body::from(body))
        .expect("static response")
}

/// GC-facing readings for the registry layout on a walked volume.
///
/// The deployer's retention loop can already see how many bytes the volume holds
/// and how many the live tags reference. The difference is the mass no deletion
/// has freed yet, but it says nothing about how old that mass is: a cache that
/// has just fetched a new digest and one that has kept an orphan since last week
/// read the same. This scan names the unreferenced manifest revisions directly —
/// count, compressed bytes and the oldest age — so the restart that runs
/// `garbage-collect -m` can be timed by a reading of the thing it removes.
///
/// A directory without `docker/registry/v2/repositories` is not a registry and
/// produces no series: "this volume has no registry" and "the registry has no
/// unreferenced manifests" are different answers, and only the second is a zero.
mod registry_gc {
    use super::DataVolumeObservable;
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::SystemTime;

    use cog_core::contract::observability::RawMetric;

    pub const UNREFERENCED_COUNT: &str =
        cog_core::claim_footprint::UNREFERENCED_MANIFEST_COUNT_METRIC;
    pub const UNREFERENCED_BYTES: &str =
        cog_core::claim_footprint::UNREFERENCED_MANIFEST_BYTES_METRIC;
    pub const UNREFERENCED_OLDEST_AGE: &str =
        cog_core::claim_footprint::UNREFERENCED_MANIFEST_OLDEST_AGE_METRIC;

    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Readings {
        pub count: u64,
        pub bytes: u64,
        pub oldest_age_seconds: u64,
    }

    /// Read one volume. `None` means the volume does not carry the registry
    /// layout, not that every reading is zero.
    pub fn scan(root: &Path) -> Option<Readings> {
        let repositories = root.join("docker/registry/v2/repositories");
        if !repositories.is_dir() {
            return None;
        }
        let now = SystemTime::now();
        let mut readings = Readings::default();
        visit_manifest_dirs(&repositories, &mut |manifest_dir| {
            scan_repository(root, manifest_dir, now, &mut readings);
        });
        Some(readings)
    }

    pub fn metrics(observables: &[Arc<DataVolumeObservable>]) -> Vec<RawMetric> {
        let mut out = Vec::new();
        for observable in observables {
            let Some(readings) = scan(observable.dir()) else {
                continue;
            };
            for (name, value) in [
                (UNREFERENCED_COUNT, readings.count),
                (UNREFERENCED_BYTES, readings.bytes),
                (UNREFERENCED_OLDEST_AGE, readings.oldest_age_seconds),
            ] {
                out.push(
                    RawMetric::new(name, value as f64)
                        .with_label(cog_core::claim_footprint::CLAIM_LABEL, observable.claim()),
                );
            }
        }
        out
    }

    /// Repositories may be nested (`cogneva/sub`); every `_manifests` directory
    /// is one repository's metadata root.
    fn visit_manifest_dirs(dir: &Path, f: &mut impl FnMut(&Path)) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if entry.file_name() == "_manifests" {
                f(&path);
            } else {
                visit_manifest_dirs(&path, f);
            }
        }
    }

    fn scan_repository(root: &Path, manifests: &Path, now: SystemTime, out: &mut Readings) {
        let referenced = referenced_revisions(&manifests.join("tags"));
        let revisions = manifests.join("revisions/sha256");
        let Ok(entries) = fs::read_dir(&revisions) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let hex = entry.file_name().to_string_lossy().to_string();
            if referenced.contains(&hex) {
                continue;
            }
            // The revision link is written when the manifest is stored and is
            // not touched by later tag moves, so its mtime is the manifest's
            // age, not the age of the last pull.
            // The link file is written when the manifest is stored; the
            // directory's own mtime can move for unrelated reasons.
            let Some(modified) = fs::metadata(path.join("link"))
                .and_then(|m| m.modified())
                .ok()
            else {
                continue;
            };
            out.count += 1;
            out.bytes += manifest_bytes(root, &hex);
            out.oldest_age_seconds = out
                .oldest_age_seconds
                .max(now.duration_since(modified).unwrap_or_default().as_secs());
        }
    }

    /// Every tag's `current/link` names one revision digest. A revision outside
    /// this set has no tag pointing at it: it is what `garbage-collect -m`
    /// removes.
    fn referenced_revisions(tags: &Path) -> HashSet<String> {
        let mut referenced = HashSet::new();
        let Ok(entries) = fs::read_dir(tags) else {
            return referenced;
        };
        for entry in entries.flatten() {
            if let Some(digest) = read_digest(&entry.path().join("current/link")) {
                referenced.insert(digest);
            }
        }
        referenced
    }

    fn read_digest(path: &Path) -> Option<String> {
        let raw = fs::read_to_string(path).ok()?;
        let digest = raw.trim();
        Some(digest.strip_prefix("sha256:").unwrap_or(digest).to_string())
    }

    /// Compressed bytes this manifest revision costs: the manifest itself, its
    /// config and every layer it names, deduplicated by digest. An index is
    /// followed one level so a multi-arch manifest is counted once per child.
    fn manifest_bytes(root: &Path, hex: &str) -> u64 {
        let mut seen = HashSet::new();
        let mut total = 0;
        sum_manifest(root, hex, &mut seen, &mut total, 0);
        total
    }

    fn sum_manifest(
        root: &Path,
        hex: &str,
        seen: &mut HashSet<String>,
        total: &mut u64,
        depth: usize,
    ) {
        let digest = format!("sha256:{hex}");
        if !seen.insert(digest) {
            return;
        }
        let blob = blob_path(root, hex);
        if let Ok(meta) = fs::metadata(&blob) {
            *total += meta.len();
        }
        let Ok(raw) = fs::read_to_string(&blob) else {
            return;
        };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        for key in ["config", "layers"] {
            let Some(value) = manifest.get(key) else {
                continue;
            };
            if let Some(items) = value.as_array() {
                for item in items {
                    add_descriptor(root, item, seen, total);
                }
            } else {
                add_descriptor(root, value, seen, total);
            }
        }
        if depth < 2 {
            if let Some(children) = manifest.get("manifests").and_then(|v| v.as_array()) {
                for child in children {
                    if let Some(child_hex) = child
                        .get("digest")
                        .and_then(|v| v.as_str())
                        .and_then(|d| d.strip_prefix("sha256:"))
                    {
                        sum_manifest(root, child_hex, seen, total, depth + 1);
                    }
                }
            }
        }
    }

    fn add_descriptor(
        root: &Path,
        item: &serde_json::Value,
        seen: &mut HashSet<String>,
        total: &mut u64,
    ) {
        let Some(digest) = item.get("digest").and_then(|v| v.as_str()) else {
            return;
        };
        if !seen.insert(digest.to_string()) {
            return;
        }
        if let Some(size) = item.get("size").and_then(|v| v.as_u64()) {
            *total += size;
            return;
        }
        if let Some(hex) = digest.strip_prefix("sha256:") {
            if let Ok(meta) = fs::metadata(blob_path(root, hex)) {
                *total += meta.len();
            }
        }
    }

    fn blob_path(root: &Path, hex: &str) -> PathBuf {
        root.join("docker/registry/v2/blobs/sha256")
            .join(&hex[..2.min(hex.len())])
            .join(hex)
            .join("data")
    }
}

/// Router over a set of already-built observables.
pub fn router(observables: Vec<Arc<DataVolumeObservable>>) -> Router {
    Router::new()
        .route("/health/live", get(health))
        .route("/health/ready", get(health))
        .route(METRICS_PATH, get(metrics))
        .with_state(WalkerState {
            observables: Arc::new(observables),
        })
}

/// Entry point for the `volume-walker` subcommand.
///
/// A declaration this process cannot act on is logged and then served anyway:
/// the probes below answer with the health of the *listener*, and both of them
/// stay green when the walker has nothing to walk. That is deliberate. This
/// container is not the only one in its pod — the process distributing images
/// cluster-wide is the other one — and a container that fails a probe takes the
/// whole pod out of service, so a missing environment variable here would stop
/// every node's image pulls to report a missing reading. The reading's absence is
/// a fact about the deployment, and it is reported where deployments are read:
/// the delivery gate asserts that a pod which declares a volume also runs a
/// walker for it, and the log line below says which declaration became nothing.
pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    // Standalone modes do not go through `run_app`, so they own their logging
    // setup; without it the lines below (the only place a bad declaration is
    // visible) would go nowhere. Through the shared initializer they also
    // outlive the container, which matters here more than elsewhere: a walker
    // that keeps restarting is the reading, and its stdout dies with it.
    // 订阅者由装配层（main.rs）在派发前装：组件不许依赖 cog-observability，
    // 而这里要的那份日志面（Loki 镜像）住在那儿。

    let (observables, problems) = data_volume::observables_from_env();
    for problem in &problems {
        tracing::error!(problem = %problem, "volume footprint declaration became no reading");
    }
    let marked: Vec<String> = observables.iter().map(|o| o.claim().to_string()).collect();
    if marked.is_empty() {
        tracing::error!(
            env = cog_core::claim_footprint::MOUNTS_ENV,
            "no volume declared; this process will serve an empty /metrics"
        );
    } else {
        tracing::info!(volumes = ?marked, "volume footprint walker measuring declared volumes");
    }

    let addr = SocketAddr::from(([0, 0, 0, 0], port_from_env()));
    // The reading belongs to the pod, so the walkers are handed no stop signal:
    // a walker that stopped would leave its last measurement in place.
    data_volume::spawn_watchers(
        &observables,
        data_volume::scan_interval_from_env(),
        ShutdownSignal::default(),
    );
    tracing::info!(addr = %addr, "volume walker listening");
    axum::serve(
        tokio::net::TcpListener::bind(addr).await?,
        router(observables),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::scrape;
    use std::time::SystemTime;

    fn scratch(name: &str) -> cog_test_support::ScratchDir {
        cog_test_support::ScratchDir::new(&format!("volwalker-{name}"))
    }

    /// The point of the mode: the number it publishes is the bytes on the disk,
    /// under the series name the declared-size rule divides.
    ///
    /// Both halves are asserted. A walk is skipped when the volume is unreadable,
    /// and a scrape that never reached the walk would also report nothing — so
    /// the exact byte count is what says the walk happened, and the file it
    /// counted is what says the count is this volume's.
    #[tokio::test]
    async fn the_walk_publishes_what_occupies_the_volume() {
        let dir = scratch("walk");
        // 4096 bytes of content in one file. Sizes are what the walk adds up
        // (directory entries are not), so the expected reading is exact.
        std::fs::write(dir.join("blob"), vec![0u8; 4096]).unwrap();

        let (observables, problems) = data_volume::observables_from_declaration(
            None,
            Some(&format!("cogneva-registry-pvc={}", dir.display())),
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(observables.len(), 1);

        let app = router(observables.clone());
        let (status, body) = scrape(app.clone(), "/metrics").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            !body.contains("cogneva_data_volume_used_bytes"),
            "a reading before the first walk claims the volume is empty:\n{body}"
        );

        observables[0].measure_blocking().await.unwrap();
        let (status, body) = scrape(app, "/metrics").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            body.contains(
                "cogneva_data_volume_used_bytes{persistentvolumeclaim=\"cogneva-registry-pvc\"} \
                 4096"
            ),
            "walk reading missing from the scrape:\n{body}"
        );
        // The same byte count must not also be reachable under the store's own
        // series name: those two numbers differ, and one name cannot carry both.
        assert!(
            !body.contains("cogneva_registry_referenced_bytes"),
            "the walker published the store's narrower number:\n{body}"
        );
    }

    /// A declaration that yields nothing still leaves a live endpoint: the pod
    /// this runs in is not taken out of service over a missing reading, so the
    /// endpoint answering with no readings is the shape the deployment sees.
    #[tokio::test]
    async fn an_empty_declaration_serves_a_live_but_empty_endpoint() {
        let app = router(Vec::new());
        for path in ["/health/live", "/health/ready"] {
            let (status, _) = scrape(app.clone(), path).await;
            assert_eq!(status, StatusCode::OK, "{path}");
        }
        let (status, body) = scrape(app, "/metrics").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            !body.contains("cogneva_data_volume_used_bytes"),
            "no volume was declared but one was reported:\n{body}"
        );
    }

    /// A revision no tag points at is what `garbage-collect -m` removes. The
    /// reading has to name it by itself: the volume gauge sees the same bytes
    /// whether they are fresh or a week old, and the API's referenced-bytes
    /// number cannot see them at all.
    #[test]
    fn an_unreferenced_revision_reports_count_bytes_and_age() {
        let dir = scratch("registry-gc");
        let root = dir.path();
        let base = root.join("docker/registry/v2");
        let repo = base.join("repositories/cogneva/_manifests");

        let orphan = "11".repeat(32);
        let tagged = "44".repeat(32);
        let manifest = format!(
            r#"{{"schemaVersion":2,"config":{{"digest":"sha256:{}","size":100}},"layers":[{{"digest":"sha256:{}","size":900}}]}}"#,
            "22".repeat(32),
            "33".repeat(32)
        );
        let blob = base
            .join("blobs/sha256")
            .join(&orphan[..2])
            .join(&orphan)
            .join("data");
        std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
        std::fs::write(&blob, &manifest).unwrap();

        let revision = repo.join("revisions/sha256").join(&orphan);
        std::fs::create_dir_all(&revision).unwrap();
        let link = revision.join("link");
        std::fs::write(&link, format!("sha256:{orphan}")).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&link)
            .unwrap()
            .set_modified(old)
            .unwrap();

        let tagged_revision = repo.join("revisions/sha256").join(&tagged);
        std::fs::create_dir_all(&tagged_revision).unwrap();
        std::fs::write(tagged_revision.join("link"), format!("sha256:{tagged}")).unwrap();
        let tag = repo.join("tags/local/current");
        std::fs::create_dir_all(&tag).unwrap();
        std::fs::write(tag.join("link"), format!("sha256:{tagged}")).unwrap();

        let readings = registry_gc::scan(root).expect("the fixture is a registry");
        assert_eq!(
            readings.count, 1,
            "only the revision with no tag is unreferenced"
        );
        assert_eq!(
            readings.bytes,
            manifest.len() as u64 + 100 + 900,
            "the manifest, its config and its layer are the bytes the GC frees"
        );
        assert!(
            readings.oldest_age_seconds >= 3500,
            "age came from the revision link, not from the scan time: {}",
            readings.oldest_age_seconds
        );
    }

    /// A volume that does not carry the registry layout must not report three
    /// zeroes: "no registry here" and "a registry with nothing to collect" are
    /// different answers, and only the second one is a measured zero.
    #[test]
    fn a_volume_without_a_registry_layout_publishes_nothing() {
        let dir = scratch("no-registry");
        std::fs::write(dir.join("blob"), vec![0u8; 16]).unwrap();
        assert!(registry_gc::scan(dir.path()).is_none());
    }

    /// The reading has to reach the scrape, not just the scanner: a module that
    /// measures correctly but is never called from the handler publishes nothing.
    #[tokio::test]
    async fn the_registry_gc_family_is_on_the_scrape() {
        let dir = scratch("registry-gc-scrape");
        let base = dir.path().join("docker/registry/v2");
        let repo = base.join("repositories/cogneva/_manifests");
        let hex = "55".repeat(32);
        let blob = base
            .join("blobs/sha256")
            .join(&hex[..2])
            .join(&hex)
            .join("data");
        std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
        std::fs::write(&blob, r#"{"schemaVersion":2}"#).unwrap();
        let revision = repo.join("revisions/sha256").join(&hex);
        std::fs::create_dir_all(&revision).unwrap();
        std::fs::write(revision.join("link"), format!("sha256:{hex}")).unwrap();

        let (observables, problems) = data_volume::observables_from_declaration(
            None,
            Some(&format!("cogneva-registry-pvc={}", dir.display())),
        );
        assert!(problems.is_empty(), "{problems:?}");
        let (status, body) = scrape(router(observables), "/metrics").await;
        assert_eq!(status, StatusCode::OK);
        for name in [
            registry_gc::UNREFERENCED_COUNT,
            registry_gc::UNREFERENCED_BYTES,
            registry_gc::UNREFERENCED_OLDEST_AGE,
        ] {
            assert!(
                body.contains(&format!(
                    "{name}{{persistentvolumeclaim=\"cogneva-registry-pvc\"}}"
                )),
                "{name} missing from the scrape:\n{body}"
            );
        }
    }
}
