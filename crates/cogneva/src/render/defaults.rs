//! Renderer-owned fixed policy and canonical delivery inputs.
//!
//! The renderer is the single source for what a delivery declares. A caller
//! (bootstrap on a node, the deploy script, a test) supplies only what it
//! measured or fixed content assets; everything that is a policy value or the
//! canonical per-workload declaration lives here, once.
//!
//! Containers carry no resource declarations in the rendered set: workloads
//! start unbounded and the measured resource loop writes requests/limits after
//! its window covers them.

use super::configmaps::ConfigInputs;
use super::{Inputs, Profile, RenderError, TopologyReadings};

/// Pod termination grace period, the one enforced shutdown bound.
// cap: fixed — the kubelet termination grace convention the delivery declares; budget and margin are derived from it.
pub const SHUTDOWN_GRACE_SECONDS: u64 = 45;
/// Teardown margin held back from the grace period before the drain budget.
// cap: fixed — the named teardown margin convention held back before the drain budget.
pub const SHUTDOWN_TEARDOWN_MARGIN_MS: u64 = 15_000;
/// Drain budget passed to the process: the grace period minus the teardown margin.
// cap: fixed — derived from SHUTDOWN_GRACE_SECONDS and SHUTDOWN_TEARDOWN_MARGIN_MS, not a dial.
pub const SHUTDOWN_BUDGET_MS: u64 = SHUTDOWN_GRACE_SECONDS * 1000 - SHUTDOWN_TEARDOWN_MARGIN_MS;

/// The in-cluster registry image reference a node pulls for the given tag.
pub fn local_registry_image(tag: &str) -> String {
    format!(
        "localhost:{}/cogneva:{tag}",
        super::configmaps::REGISTRY_NODE_PORT
    )
}

/// The cluster's civil timezone, written into every container and the database.
pub const CLUSTER_TIMEZONE: &str = "Asia/Shanghai";

/// Measured and fixed inputs a delivery caller hands to the renderer.
#[derive(Debug, Clone)]
pub struct DeliveryReadings {
    pub namespace: String,
    pub profile: Profile,
    pub image: String,
    pub ready_servers: usize,
    pub total_nodes: usize,
    /// Sum of Ready nodes' allocatable ephemeral-storage (bytes), 0 when unmeasured.
    pub cluster_disk_capacity_bytes: u64,
    /// Measured backup RPO in seconds; 0 keeps the declared fallback schedule.
    pub backup_rpo_seconds: u64,
    pub config: ConfigInputs,
    pub gateway_max_replicas: u32,
    pub security_gateway_max_replicas: u32,
}

impl DeliveryReadings {
    /// Build the renderer inputs for one delivery.
    pub fn inputs(&self) -> Result<Inputs, RenderError> {
        if self.image.trim().is_empty() {
            return Err(RenderError::Config(
                "delivery image is empty: the image reference is a reading".into(),
            ));
        }
        Ok(Inputs {
            namespace: self.namespace.clone(),
            profile: self.profile,
            ready_servers: self.ready_servers,
            image: self.image.clone(),
            secrets_create: false,
            gateway_max_replicas: self.gateway_max_replicas.max(1),
            security_gateway_max_replicas: self.security_gateway_max_replicas.max(1),
            topology: TopologyReadings {
                total_nodes: self.total_nodes,
                cluster_disk_capacity_bytes: self.cluster_disk_capacity_bytes,
                backup_rpo_seconds: self.backup_rpo_seconds,
            },
            config: self.config.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn all_profiles_render_end_to_end_from_the_repo_assets() {
        let cogneva_json = include_str!("../../../../config/cogneva.json").to_string();
        let mut prompts = BTreeMap::new();
        prompts.insert(
            "default.yaml".into(),
            include_str!("../../../../prompts/default.yaml").to_string(),
        );
        prompts.insert(
            "system_prompts.yaml".into(),
            include_str!("../../../../prompts/system_prompts.yaml").to_string(),
        );
        let db_bootstrap = serde_json::json!({
            "db-role-bootstrap.sh": crate::render::db_role_bootstrap::SCRIPT
        })
        .to_string();
        let registry_sites = crate::render::asset_defaults::registry_sites_json().to_string();
        for (profile, name, evolution_config) in [
            (
                Profile::Single,
                "single",
                crate::render::asset_defaults::evolution_config_json("single")
                    .expect("single evolution config"),
            ),
            (
                Profile::Multi,
                "multi",
                crate::render::asset_defaults::evolution_config_json("multi")
                    .expect("multi evolution config"),
            ),
            (
                Profile::Standard,
                "standard",
                crate::render::asset_defaults::evolution_config_json("standard")
                    .expect("standard evolution config"),
            ),
        ] {
            let r = DeliveryReadings {
                namespace: "cogneva".into(),
                profile,
                image: "registry.example.invalid/cogneva:main-abc".into(),
                ready_servers: if profile == Profile::Multi { 3 } else { 1 },
                total_nodes: if profile == Profile::Multi { 6 } else { 1 },
                cluster_disk_capacity_bytes: 500 * (1 << 30),
                backup_rpo_seconds: 0,
                config: ConfigInputs {
                    cogneva_json: cogneva_json.clone(),
                    prompts: prompts.clone(),
                    evolution_config: evolution_config.to_string(),
                    db_role_bootstrap: db_bootstrap.clone(),
                    registry_sites: registry_sites.clone(),
                },
                gateway_max_replicas: 2,
                security_gateway_max_replicas: 1,
            };
            let docs = super::super::render(&r.inputs().unwrap()).unwrap();
            assert!(!docs.iter().any(|d| d["kind"] == "LimitRange"), "{name}");
            assert!(!docs.iter().any(|d| d["kind"] == "ResourceQuota"), "{name}");
            if profile == Profile::Multi {
                assert!(
                    docs.iter()
                        .any(|d| d["metadata"]["name"] == "cogneva-registry-sites"),
                    "multi: missing registry-sites ConfigMap"
                );
            }
            let yaml = super::super::render_yaml(&r.inputs().unwrap()).unwrap();
            assert!(
                yaml.len() > 1000,
                "{name}: rendered yaml is suspiciously small"
            );
        }
    }
}
