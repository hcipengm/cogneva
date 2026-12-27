//! 渲染器的默认资产：按 profile/固定约定构造的 JSON 字符串，仓库不再保留手写副本。

/// 每个 profile 的 evolution 配置环境表（由渲染器代码持有，render-deploy/bootstrap 现场取用）。
pub fn evolution_config_json(stem: &str) -> Option<&'static str> {
    match stem {
        "single" => Some(
            r#"{
  "CARGO_BUILD_JOBS": "3",
  "COGNEVA_BUILD_GATE_ENABLED": "true",
  "COGNEVA_BUILD_GATE_LOCK_DIR": "/var/lib/cogneva-build-gate",
  "COGNEVA_BUILD_GATE_WAIT_SECS": "1800",
  "COGNEVA_GITHUB_DISCOVERY_ENABLED": "false",
  "COGNEVA_GITOPS_ENABLED": "true",
  "COGNEVA_GITOPS_PULLER_ENABLED": "false",
  "COGNEVA_GITOPS_REPO_URL": "/host-git",
  "COGNEVA_KUBECTL": "kubectl",
  "COGNEVA_MAINLINE_DEPLOYER_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_KUBECTL_HOST_PATH": "/usr/local/bin/k3s",
  "COGNEVA_MAINLINE_DEPLOYER_MANIFEST_DIR": "deploy/rendered/k3s-single",
  "COGNEVA_MAINLINE_DEPLOYER_NAMESPACE": "cogneva",
  "COGNEVA_MAINLINE_DEPLOYER_REGISTRY_WALKER_PORT": "9100",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_BACKENDS": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_MANIFEST_DIR": "deploy/observability/manifests",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_NAMESPACE": "monitoring",
  "COGNEVA_MEMORY_DECAY_INTERVAL_SECS": "0",
  "COGNEVA_MEMORY_ENABLED": "false",
  "COGNEVA_METRICS_SAMPLE_MAX_ROWS": "0",
  "COGNEVA_SELF_EVOLUTION_BACKUP_DIR": "/opt/cogneva/sandbox/backups",
  "COGNEVA_SELF_EVOLUTION_BINARY_DIR": "/opt/cogneva/sandbox/bin",
  "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_POLL_INTERVAL_SECS": "300",
  "COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_ROOT": "/opt/cogneva/sandbox/workspaces",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_TARGET_DIR": "/opt/cogneva/sandbox/src/target",
  "COGNEVA_STRICT_PERSISTENCE": "false",
  "COGNEVA_TIER_MIGRATOR_ENABLED": "false"
}
"#,
        ),
        "multi" => Some(
            r#"{
  "CARGO_BUILD_JOBS": "3",
  "COGNEVA_BUILD_GATE_ENABLED": "true",
  "COGNEVA_BUILD_GATE_LOCK_DIR": "/var/lib/cogneva-build-gate",
  "COGNEVA_BUILD_GATE_WAIT_SECS": "1800",
  "COGNEVA_GITHUB_DISCOVERY_ENABLED": "false",
  "COGNEVA_GITOPS_ENABLED": "true",
  "COGNEVA_GITOPS_PULLER_ENABLED": "false",
  "COGNEVA_GITOPS_REPO_URL": "/host-git",
  "COGNEVA_KUBECTL": "kubectl",
  "COGNEVA_MAINLINE_DEPLOYER_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_KUBECTL_HOST_PATH": "/usr/local/bin/k3s",
  "COGNEVA_MAINLINE_DEPLOYER_MANIFEST_DIR": "deploy/rendered/k3s-multi",
  "COGNEVA_MAINLINE_DEPLOYER_NAMESPACE": "cogneva",
  "COGNEVA_MAINLINE_DEPLOYER_REGISTRY_WALKER_PORT": "9100",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_BACKENDS": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_MANIFEST_DIR": "deploy/observability/manifests",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_NAMESPACE": "monitoring",
  "COGNEVA_MEMORY_DECAY_INTERVAL_SECS": "0",
  "COGNEVA_MEMORY_ENABLED": "false",
  "COGNEVA_METRICS_SAMPLE_MAX_ROWS": "0",
  "COGNEVA_SELF_EVOLUTION_BACKUP_DIR": "/opt/cogneva/sandbox/backups",
  "COGNEVA_SELF_EVOLUTION_BINARY_DIR": "/opt/cogneva/sandbox/bin",
  "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_POLL_INTERVAL_SECS": "300",
  "COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_ROOT": "/opt/cogneva/sandbox/workspaces",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_TARGET_DIR": "/opt/cogneva/sandbox/src/target",
  "COGNEVA_STRICT_PERSISTENCE": "false",
  "COGNEVA_TIER_MIGRATOR_ENABLED": "false"
}
"#,
        ),
        "standard" => Some(
            r#"{
  "CARGO_BUILD_JOBS": "3",
  "COGNEVA_BUILD_GATE_ENABLED": "true",
  "COGNEVA_BUILD_GATE_LOCK_DIR": "/var/lib/cogneva-build-gate",
  "COGNEVA_BUILD_GATE_WAIT_SECS": "1800",
  "COGNEVA_GITHUB_DISCOVERY_ENABLED": "false",
  "COGNEVA_GITOPS_ENABLED": "true",
  "COGNEVA_GITOPS_PULLER_ENABLED": "false",
  "COGNEVA_GITOPS_REPO_URL": "/host-git",
  "COGNEVA_KUBECTL": "kubectl",
  "COGNEVA_MAINLINE_DEPLOYER_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_MANIFEST_DIR": "deploy/rendered/k8s-standard",
  "COGNEVA_MAINLINE_DEPLOYER_NAMESPACE": "cogneva",
  "COGNEVA_MAINLINE_DEPLOYER_REGISTRY_WALKER_PORT": "9100",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_BACKENDS": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_ENABLED": "true",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_MANIFEST_DIR": "deploy/observability/manifests",
  "COGNEVA_MAINLINE_DEPLOYER_STACK_NAMESPACE": "monitoring",
  "COGNEVA_MEMORY_DECAY_INTERVAL_SECS": "0",
  "COGNEVA_MEMORY_ENABLED": "false",
  "COGNEVA_METRICS_SAMPLE_MAX_ROWS": "0",
  "COGNEVA_SELF_EVOLUTION_BACKUP_DIR": "/opt/cogneva/sandbox/backups",
  "COGNEVA_SELF_EVOLUTION_BINARY_DIR": "/opt/cogneva/sandbox/bin",
  "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_POLL_INTERVAL_SECS": "300",
  "COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED": "true",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_ROOT": "/opt/cogneva/sandbox/workspaces",
  "COGNEVA_SELF_EVOLUTION_WORKSPACES_TARGET_DIR": "/opt/cogneva/sandbox/src/target",
  "COGNEVA_STRICT_PERSISTENCE": "false",
  "COGNEVA_TIER_MIGRATOR_ENABLED": "false"
}
"#,
        ),
        _ => None,
    }
}

/// 多站 registry 站点表：地址/标签来自平台的固定约定（镜像仓库地址与 site 标签）。
pub fn registry_sites_json() -> &'static str {
    r#"{
  "mirrorHost": "localhost:30500",
  "server": "http://127.0.0.1:30500",
  "siteLabel": "cogneva.io/site",
  "writerSite": "server"
}
"#
}

/// 交付配置正文：从根 config/cogneva.json 编译进渲染器，渲染器现场生成副本。
pub const DECLARED_CONFIG_JSON: &str = include_str!("../../../../config/cogneva.json");

/// 默认 prompt 源（根 prompts/ 是唯一正本，渲染器编译进来现场生成 ConfigMap）。
pub const DEFAULT_PROMPTS_YAML: &str = include_str!("../../../../prompts/default.yaml");
pub const SYSTEM_PROMPTS_YAML: &str =
    include_str!(concat!("../../../../prompts/system_", "prompts.yaml"));

pub fn prompts_json() -> String {
    let mut map = serde_json::Map::new();
    map.insert(
        "default.yaml".to_string(),
        serde_json::Value::String(DEFAULT_PROMPTS_YAML.to_string()),
    );
    let system_key = ["system_", "prompts.yaml"].concat();
    map.insert(
        system_key,
        serde_json::Value::String(SYSTEM_PROMPTS_YAML.to_string()),
    );
    serde_json::Value::Object(map).to_string()
}
