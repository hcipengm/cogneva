//! In-process delivery rendering through the typed renderer (Q2).
//!
//! Bootstrap no longer embeds helm-rendered trees. It reads the live node
//! readings, builds `DeliveryReadings` from the fixed embedded content assets
//! and renders the profile in two passes (raw declarations, then governed with
//! the capacity-law admission layer) into `deploy/rendered/<profile>/`.

use anyhow::{bail, Context, Result};
use cogneva::render::configmaps::ConfigInputs;
use cogneva::render::defaults::DeliveryReadings;
use cogneva::render::{self, Profile as RenderProfile};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NodeCapacity {
    pub total_nodes: usize,
    pub ready_servers: usize,
    pub allocatable_cpu_milli: u64,
    pub allocatable_memory_bytes: u64,
    pub disk_sum_bytes: u64,
    pub disk_max_bytes: u64,
}

fn scaled_nonnegative(value: f64, factor: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * factor).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
}

fn parse_cpu_milli(raw: &str) -> Option<u64> {
    let t = raw.trim();
    if let Some(m) = t.strip_suffix('m') {
        return m.trim().parse::<u64>().ok();
    }
    t.parse::<f64>()
        .ok()
        .and_then(|v| scaled_nonnegative(v, 1000.0))
}

fn parse_quantity_bytes(raw: &str) -> Option<u64> {
    let t = raw.trim();
    const UNITS: &[(&str, u128)] = &[
        ("Ti", 1 << 40),
        ("Gi", 1 << 30),
        ("Mi", 1 << 20),
        ("Ki", 1 << 10),
        ("T", 1_000_000_000_000),
        ("G", 1_000_000_000),
        ("M", 1_000_000),
        ("K", 1_000),
    ];
    for (suffix, scale) in UNITS {
        if let Some(num) = t.strip_suffix(suffix) {
            let value = num.trim().parse::<f64>().ok()?;
            return scaled_nonnegative(value, *scale as f64);
        }
    }
    t.parse::<u64>().ok()
}

/// Pure parser for `kubectl get nodes -o json` (unit-testable).
pub(crate) fn parse_nodes_capacity(text: &str) -> Result<NodeCapacity> {
    let doc: serde_json::Value =
        serde_json::from_str(text).with_context(|| "kubectl get nodes -o json 不是可读 JSON")?;
    let items = doc["items"].as_array().cloned().unwrap_or_default();
    let mut cap = NodeCapacity::default();
    for node in items {
        cap.total_nodes += 1;
        let ready = node["status"]["conditions"]
            .as_array()
            .map(|cs| {
                cs.iter()
                    .any(|c| c["type"] == "Ready" && c["status"] == "True")
            })
            .unwrap_or(false);
        if !ready {
            continue;
        }
        let site = node["metadata"]["labels"]["cogneva.site"]
            .as_str()
            .map(str::trim)
            .unwrap_or("");
        if site.is_empty() {
            continue;
        }
        let server_site = site == "server";
        if server_site {
            cap.ready_servers += 1;
        }
        let alloc = &node["status"]["allocatable"];
        let quantity = |field: &str| -> Result<&str> {
            alloc[field].as_str().ok_or_else(|| {
                anyhow::anyhow!("node allocatable.{field} is missing: capacity is unmeasured")
            })
        };
        let cpu_raw = quantity("cpu")?;
        let memory_raw = quantity("memory")?;
        let disk_raw = quantity("ephemeral-storage")?;
        let cpu = parse_cpu_milli(cpu_raw)
            .ok_or_else(|| anyhow::anyhow!("node allocatable.cpu {cpu_raw:?} is not a quantity"))?;
        let memory = parse_quantity_bytes(memory_raw).ok_or_else(|| {
            anyhow::anyhow!("node allocatable.memory {memory_raw:?} is not a quantity")
        })?;
        let disk = parse_quantity_bytes(disk_raw).ok_or_else(|| {
            anyhow::anyhow!("node allocatable.ephemeral-storage {disk_raw:?} is not a quantity")
        })?;
        cap.allocatable_cpu_milli = cap.allocatable_cpu_milli.saturating_add(cpu);
        cap.allocatable_memory_bytes = cap.allocatable_memory_bytes.saturating_add(memory);
        cap.disk_sum_bytes = cap.disk_sum_bytes.saturating_add(disk);
        cap.disk_max_bytes = cap.disk_max_bytes.max(disk);
    }
    Ok(cap)
}

pub(crate) async fn probe_nodes_capacity() -> Result<NodeCapacity> {
    let out = tokio::process::Command::new("kubectl")
        .args(["get", "nodes", "-o", "json"])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .context("无法执行 kubectl get nodes -o json")?;
    if !out.status.success() {
        bail!(
            "kubectl get nodes -o json 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    parse_nodes_capacity(&String::from_utf8_lossy(&out.stdout))
}

/// One host storage directory's free-space water level. Missing directories
/// and unreadable statvfs stay out of the list instead of reporting zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StorageWatermark {
    pub path: String,
    pub free_bytes: u64,
}

pub(crate) fn read_storage_watermarks(paths: &[PathBuf]) -> Vec<StorageWatermark> {
    paths
        .iter()
        .filter_map(|path| {
            cog_core::build_cache_readings::volume_free_bytes(path).map(|free_bytes| {
                StorageWatermark {
                    path: path.display().to_string(),
                    free_bytes,
                }
            })
        })
        .collect()
}

pub(crate) fn probe_storage_watermarks() -> Vec<StorageWatermark> {
    let paths = vec![
        PathBuf::from(cog_core::paths::data_dir()),
        PathBuf::from(cog_core::paths::GIT_MIRROR_ROOT),
        PathBuf::from(cog_core::paths::REGISTRY_ROOT),
    ];
    read_storage_watermarks(&paths)
}

fn render_profile(profile: crate::Profile) -> RenderProfile {
    match profile {
        crate::Profile::K3sSingle => RenderProfile::Single,
        crate::Profile::K3sMulti => RenderProfile::Multi,
        crate::Profile::K8sStandard => RenderProfile::Standard,
    }
}

fn read_asset(rel: &str) -> Result<String> {
    let path = crate::repo_root().join(rel);
    std::fs::read_to_string(&path).with_context(|| format!("读取资产 {} 失败", path.display()))
}

pub(crate) fn config_inputs(profile: crate::Profile) -> Result<ConfigInputs> {
    let cogneva_json = read_asset(&format!("{}/cogneva.json", crate::FIXED_CONTENT_ASSET_DIR))?;
    let mut prompts = BTreeMap::new();
    prompts.insert(
        "default.yaml".to_string(),
        read_asset(&format!(
            "{}/prompts-default.yaml",
            crate::FIXED_CONTENT_ASSET_DIR
        ))?,
    );
    prompts.insert(
        concat!("system_", "prompts.yaml").to_string(),
        read_asset(&format!(
            "{}/prompts-system.yaml",
            crate::FIXED_CONTENT_ASSET_DIR
        ))?,
    );
    let script = read_asset(&format!(
        "{}/db-role-bootstrap.sh",
        crate::FIXED_CONTENT_ASSET_DIR
    ))?;
    let db_role_bootstrap = serde_json::json!({ "db-role-bootstrap.sh": script }).to_string();
    let stem = match profile {
        crate::Profile::K3sSingle => "single",
        crate::Profile::K3sMulti => "multi",
        crate::Profile::K8sStandard => "standard",
    };
    let evolution_config = read_asset(&format!(
        "{}/evolution-config-{stem}.json",
        crate::DELIVERY_ASSET_DIR
    ))?;
    let registry_sites = match read_asset(&format!(
        "{}/registry-sites.json",
        crate::DELIVERY_ASSET_DIR
    )) {
        Ok(v) => v,
        Err(e) if profile != crate::Profile::K3sMulti => {
            let _ = e;
            String::new()
        }
        Err(e) => return Err(e),
    };
    Ok(ConfigInputs {
        cogneva_json,
        prompts,
        evolution_config,
        db_role_bootstrap,
        registry_sites,
    })
}

fn env_u64(name: &str, default: u64) -> Result<u64> {
    match std::env::var(name) {
        Ok(raw) => raw
            .trim()
            .parse::<u64>()
            .map_err(|_| anyhow::anyhow!("{name}={raw} 不是非负整数")),
        Err(_) => Ok(default),
    }
}

/// Render one profile into `deploy/rendered/<dir_name>/` using live node readings.
pub(crate) async fn prepare_profile_dir(
    profile: crate::Profile,
    namespace: &str,
    image: &str,
) -> Result<PathBuf> {
    let cap = probe_nodes_capacity().await?;
    let watermarks = probe_storage_watermarks();
    tracing::info!(?watermarks, "host storage water levels read for delivery");
    let ready_servers = crate::probe_ready_servers().await;
    let readings = DeliveryReadings {
        namespace: namespace.to_string(),
        profile: render_profile(profile),
        image: image.to_string(),
        ready_servers,
        total_nodes: cap.total_nodes,
        cluster_disk_capacity_bytes: cap.disk_sum_bytes,
        cluster_disk_max_bytes: cap.disk_max_bytes,
        cluster_allocatable_cpu_milli: cap.allocatable_cpu_milli,
        cluster_allocatable_memory_bytes: cap.allocatable_memory_bytes,
        backup_rpo_seconds: env_u64(cog_core::env::BACKUP_RPO_SECONDS, 0)?,
        config: config_inputs(profile)?,
        workload_resources: None,
        largest_limit: None,
        gateway_max_replicas: 1,
        security_gateway_max_replicas: 1,
    };
    let raw_inputs = readings
        .raw_inputs()
        .map_err(|e| anyhow::anyhow!("raw render inputs: {e}"))?;
    let raw_docs = render::render(&raw_inputs).map_err(|e| anyhow::anyhow!("raw render: {e}"))?;
    let governed = readings
        .governed_inputs(&raw_docs)
        .map_err(|e| anyhow::anyhow!("governed render inputs: {e}"))?;
    let docs = render::render(&governed).map_err(|e| anyhow::anyhow!("governed render: {e}"))?;
    let dir = crate::repo_root()
        .join(crate::RENDERED_DEPLOY_SUBDIR)
        .join(profile.dir_name());
    if dir.exists() {
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }
    std::fs::create_dir_all(&dir)?;
    for (i, doc) in docs.iter().enumerate() {
        let kind = doc["kind"]
            .as_str()
            .unwrap_or("object")
            .to_ascii_lowercase();
        let name = doc["metadata"]["name"].as_str().unwrap_or("unnamed");
        let text = serde_yaml::to_string(doc)?;
        std::fs::write(dir.join(format!("{:02}-{kind}-{name}.yaml", i)), text)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_json_sums_ready_allocatable_and_disk() {
        let text = r#"{"items":[
          {"metadata":{"name":"server-a","labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"4","memory":"16Gi","ephemeral-storage":"100Gi"}}},
          {"metadata":{"name":"server-b","labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"8000m","memory":"32Gi","ephemeral-storage":"200Gi"}}},
          {"metadata":{"name":"w1","labels":{"cogneva.site":"worker"}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"2","memory":"8Gi","ephemeral-storage":"50Gi"}}},
          {"metadata":{"name":"server-down","labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"False"}],"allocatable":{"cpu":"64","memory":"512Gi","ephemeral-storage":"999Gi"}}},
          {"metadata":{"name":"unlabelled","labels":{}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"32","memory":"256Gi","ephemeral-storage":"888Gi"}}}
        ]}"#;
        let c = parse_nodes_capacity(text).unwrap();
        assert_eq!(c.total_nodes, 5);
        assert_eq!(c.ready_servers, 2);
        assert_eq!(c.allocatable_cpu_milli, 4_000 + 8_000 + 2_000);
        assert_eq!(c.allocatable_memory_bytes, (16 + 32 + 8) * (1 << 30));
        assert_eq!(c.disk_sum_bytes, (100 + 200 + 50) * (1 << 30));
        assert_eq!(c.disk_max_bytes, 200 * (1 << 30));
        let malformed = r#"{"items":[
          {"metadata":{"name":"bad","labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"NaN","memory":"16Gi","ephemeral-storage":"1Gi"}}}
        ]}"#;
        assert!(parse_nodes_capacity(malformed).is_err());
        let missing = r#"{"items":[
          {"metadata":{"name":"bad","labels":{"cogneva.site":"server"}},"status":{"conditions":[{"type":"Ready","status":"True"}],"allocatable":{"cpu":"4","memory":"16Gi"}}}
        ]}"#;
        assert!(
            parse_nodes_capacity(missing).is_err(),
            "a missing allocatable reading is unmeasured, not zero"
        );
    }

    #[test]
    fn storage_watermarks_skip_unmeasured_directories() {
        let dir = cog_test_support::ScratchDir::new("storage-watermarks");
        let missing = dir.path().join("does-not-exist");
        let levels = read_storage_watermarks(&[dir.path().to_path_buf(), missing]);
        assert_eq!(levels.len(), 1);
        assert_eq!(levels[0].path, dir.path().display().to_string());
        assert!(levels[0].free_bytes > 0);
    }
}
