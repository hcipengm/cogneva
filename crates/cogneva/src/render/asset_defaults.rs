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

/// 离线渲染的额度标定产物（由 project-resource-governance.py 生成，渲染器代码持有默认标定）。
pub const GOVERNANCE_VALUES_K3S_SINGLE: &str = r#"# GENERATED by deploy/scripts/project-resource-governance.py — DO NOT EDIT.
# 输入：渲染集里各工作负载自己的声明（容器 limits/requests、副本数、滚动策略、
#       PVC 声明）＋ DaemonSet 逐节点铺开时的节点数。输出：这套清单必须为
#       自己留出的额度。换一套工作负载，这份数跟着变——它不描述任何一台机器。
# topology-nodes: 6
# ↑ 节点数取自渲染时连着的那个集群。没有集群的 --check 按这一行重算，所以它
#   与下面那些数同属这份产物：拓扑变了，要在一份连得上目标集群的检出上重渲染。
# pg-sharing: 6
# pg-pools: 5
# pg-in-use-peak: 6
# pg-pool-max: 6
# ↑ 连接上限的读数：每池实测并发峰值与当时的池上限（被上限截断时按「至少」读）；
#   没有集群的 --check 按这几行重算，与 topology-nodes 同属这份产物。
# capacity-cpu-milli: 92000
# capacity-memory-bytes: 179166302208
# capacity-slots: 66
# ↑ 容量律的输入：全集群 allocatable 的 CPU/内存与本渲染集的最坏同时共存容器数。
#   默认 request=limit=均等一份；没有集群的 --check 按这几行重算。
# capacity-storage-bytes: 2477916286468
# capacity-storage-max-bytes: 1003912423456
# ↑ 盘：Ready 节点 allocatable.ephemeral-storage 之和与单台最大值；
#   存储额度和单卷上限按它算，没有集群的 --check 按这两行重算。
# largest-limit-cpu-milli: 8000
# largest-limit-memory-bytes: 17179869184
# largest-limit-source: live
# ↑ 活工作负载的最大单容器 limits（准入上限必须 ≥ 它）：渲染时从连着的
#   集群量到；没有集群时按这份产物自己的首部重算，或显式给读数。
# 实测 workload-resources-json: {"cogneva":{"limits":{"cpu":"4","memory":"12Gi"},"requests":{"cpu":"230m","memory":"1104Mi"}},"cogneva-claim-store":{"limits":{"cpu":"1","memory":"2Gi"},"requests":{"cpu":"10m","memory":"32Mi"}},"cogneva-evolution":{"limits":{"cpu":"8","memory":"16Gi"},"requests":{"cpu":"2050m","memory":"3408Mi"}},"cogneva-host-ledger":{"limits":{"cpu":"100m","memory":"128Mi"},"requests":{"cpu":"10m","memory":"16Mi"}},"cogneva-registry":{"limits":{"cpu":"200m","memory":"256Mi"},"requests":{"cpu":"20m","memory":"32Mi"}},"cogneva-sandbox-executor":{"limits":{"cpu":"4","memory":"8Gi"},"requests":{"cpu":"50m","memory":"144Mi"}},"cogneva-security-gateway":{"limits":{"cpu":"500m","memory":"512Mi"},"requests":{"cpu":"10m","memory":"32Mi"}},"postgres":{"limits":{"cpu":"2","memory":"2Gi"},"requests":{"cpu":"500m","memory":"512Mi"}},"redis":{"limits":{"cpu":"500m","memory":"2Gi"},"requests":{"cpu":"100m","memory":"128Mi"}}}
# ↑ 每工作负载第一容器的活 requests/limits 读数：渲染集里不声明 resources
#   的工作负载由回路按实测抬高，这份读数就是下一次渲染要写回去的值。
resourceGovernance:
  quota:
    requestsCpu: "21"
    requestsMemory: 39Gi
    limitsCpu: "70"
    limitsMemory: 141Gi
    pods: "51"
    requestsStorage: 2308Gi
  runtimeSum:
    limitsCpu: "0"
    limitsMemory: 0Gi
  limitRange:
    defaultCpu: "1393m"
    defaultMemory: 2588Mi
    defaultRequestCpu: "1393m"
    defaultRequestMemory: 2588Mi
    maxCpu: "8"
    maxMemory: 16Gi
    pvcMaxStorage: 935Gi
  postgresMaxConnections: 213
  workloads:
    cogneva:
      requests: {cpu: "230m", memory: "1104Mi"}
      limits: {cpu: "4", memory: "12Gi"}
    cogneva-claim-store:
      requests: {cpu: "10m", memory: "32Mi"}
      limits: {cpu: "1", memory: "2Gi"}
    cogneva-evolution:
      requests: {cpu: "2050m", memory: "3408Mi"}
      limits: {cpu: "8", memory: "16Gi"}
    cogneva-host-ledger:
      requests: {cpu: "10m", memory: "16Mi"}
      limits: {cpu: "100m", memory: "128Mi"}
    cogneva-registry:
      requests: {cpu: "20m", memory: "32Mi"}
      limits: {cpu: "200m", memory: "256Mi"}
    cogneva-sandbox-executor:
      requests: {cpu: "50m", memory: "144Mi"}
      limits: {cpu: "4", memory: "8Gi"}
    cogneva-security-gateway:
      requests: {cpu: "10m", memory: "32Mi"}
      limits: {cpu: "500m", memory: "512Mi"}
    postgres:
      requests: {cpu: "500m", memory: "512Mi"}
      limits: {cpu: "2", memory: "2Gi"}
    redis:
      requests: {cpu: "100m", memory: "128Mi"}
      limits: {cpu: "500m", memory: "2Gi"}
"#;

/// 离线渲染的额度标定产物（由 project-resource-governance.py 生成，渲染器代码持有默认标定）。
pub const GOVERNANCE_VALUES_K3S_MULTI: &str = r#"# GENERATED by deploy/scripts/project-resource-governance.py — DO NOT EDIT.
# 输入：渲染集里各工作负载自己的声明（容器 limits/requests、副本数、滚动策略、
#       PVC 声明）＋ DaemonSet 逐节点铺开时的节点数。输出：这套清单必须为
#       自己留出的额度。换一套工作负载，这份数跟着变——它不描述任何一台机器。
# topology-nodes: 6
# ↑ 节点数取自渲染时连着的那个集群。没有集群的 --check 按这一行重算，所以它
#   与下面那些数同属这份产物：拓扑变了，要在一份连得上目标集群的检出上重渲染。
# pg-sharing: 6
# pg-pools: 5
# pg-in-use-peak: 6
# pg-pool-max: 6
# ↑ 连接上限的读数：每池实测并发峰值与当时的池上限（被上限截断时按「至少」读）；
#   没有集群的 --check 按这几行重算，与 topology-nodes 同属这份产物。
# capacity-cpu-milli: 92000
# capacity-memory-bytes: 179166302208
# capacity-slots: 69
# ↑ 容量律的输入：全集群 allocatable 的 CPU/内存与本渲染集的最坏同时共存容器数。
#   默认 request=limit=均等一份；没有集群的 --check 按这几行重算。
# capacity-storage-bytes: 2477916286468
# capacity-storage-max-bytes: 1003912423456
# ↑ 盘：Ready 节点 allocatable.ephemeral-storage 之和与单台最大值；
#   存储额度和单卷上限按它算，没有集群的 --check 按这两行重算。
# largest-limit-cpu-milli: 8000
# largest-limit-memory-bytes: 17179869184
# largest-limit-source: live
# ↑ 活工作负载的最大单容器 limits（准入上限必须 ≥ 它）：渲染时从连着的
#   集群量到；没有集群时按这份产物自己的首部重算，或显式给读数。
# 实测 workload-resources-json: {"cogneva":{"limits":{"cpu":"4","memory":"12Gi"},"requests":{"cpu":"230m","memory":"1104Mi"}},"cogneva-claim-store":{"limits":{"cpu":"1","memory":"2Gi"},"requests":{"cpu":"10m","memory":"32Mi"}},"cogneva-edge":{"limits":{"cpu":"2","memory":"3Gi"},"requests":{"cpu":"500m","memory":"512Mi"}},"cogneva-evolution":{"limits":{"cpu":"8","memory":"16Gi"},"requests":{"cpu":"2050m","memory":"3408Mi"}},"cogneva-host-ledger":{"limits":{"cpu":"100m","memory":"128Mi"},"requests":{"cpu":"10m","memory":"16Mi"}},"cogneva-registry":{"limits":{"cpu":"200m","memory":"256Mi"},"requests":{"cpu":"20m","memory":"32Mi"}},"cogneva-sandbox-executor":{"limits":{"cpu":"4","memory":"8Gi"},"requests":{"cpu":"50m","memory":"144Mi"}},"cogneva-security-gateway":{"limits":{"cpu":"500m","memory":"512Mi"},"requests":{"cpu":"10m","memory":"32Mi"}},"redis":{"limits":{"cpu":"500m","memory":"2Gi"},"requests":{"cpu":"100m","memory":"128Mi"}}}
# ↑ 每工作负载第一容器的活 requests/limits 读数：渲染集里不声明 resources
#   的工作负载由回路按实测抬高，这份读数就是下一次渲染要写回去的值。
resourceGovernance:
  quota:
    requestsCpu: "24"
    requestsMemory: 38Gi
    limitsCpu: "80"
    limitsMemory: 154Gi
    pods: "51"
    requestsStorage: 2308Gi
  runtimeSum:
    limitsCpu: "0"
    limitsMemory: 0Gi
  limitRange:
    defaultCpu: "1333m"
    defaultMemory: 2476Mi
    defaultRequestCpu: "1333m"
    defaultRequestMemory: 2476Mi
    maxCpu: "8"
    maxMemory: 16Gi
    pvcMaxStorage: 935Gi
  postgresMaxConnections: 213
  workloads:
    cogneva:
      requests: {cpu: "230m", memory: "1104Mi"}
      limits: {cpu: "4", memory: "12Gi"}
    cogneva-claim-store:
      requests: {cpu: "10m", memory: "32Mi"}
      limits: {cpu: "1", memory: "2Gi"}
    cogneva-edge:
      requests: {cpu: "500m", memory: "512Mi"}
      limits: {cpu: "2", memory: "3Gi"}
    cogneva-evolution:
      requests: {cpu: "2050m", memory: "3408Mi"}
      limits: {cpu: "8", memory: "16Gi"}
    cogneva-host-ledger:
      requests: {cpu: "10m", memory: "16Mi"}
      limits: {cpu: "100m", memory: "128Mi"}
    cogneva-registry:
      requests: {cpu: "20m", memory: "32Mi"}
      limits: {cpu: "200m", memory: "256Mi"}
    cogneva-sandbox-executor:
      requests: {cpu: "50m", memory: "144Mi"}
      limits: {cpu: "4", memory: "8Gi"}
    cogneva-security-gateway:
      requests: {cpu: "10m", memory: "32Mi"}
      limits: {cpu: "500m", memory: "512Mi"}
    redis:
      requests: {cpu: "100m", memory: "128Mi"}
      limits: {cpu: "500m", memory: "2Gi"}
"#;

/// 离线渲染的额度标定产物（由 project-resource-governance.py 生成，渲染器代码持有默认标定）。
pub const GOVERNANCE_VALUES_K8S_STANDARD: &str = r#"# GENERATED by deploy/scripts/project-resource-governance.py — DO NOT EDIT.
# 输入：渲染集里各工作负载自己的声明（容器 limits/requests、副本数、滚动策略、
#       PVC 声明）＋ DaemonSet 逐节点铺开时的节点数。输出：这套清单必须为
#       自己留出的额度。换一套工作负载，这份数跟着变——它不描述任何一台机器。
# topology-nodes: 6
# ↑ 节点数取自渲染时连着的那个集群。没有集群的 --check 按这一行重算，所以它
#   与下面那些数同属这份产物：拓扑变了，要在一份连得上目标集群的检出上重渲染。
# pg-sharing: 6
# pg-pools: 5
# pg-in-use-peak: 6
# pg-pool-max: 6
# ↑ 连接上限的读数：每池实测并发峰值与当时的池上限（被上限截断时按「至少」读）；
#   没有集群的 --check 按这几行重算，与 topology-nodes 同属这份产物。
# capacity-cpu-milli: 92000
# capacity-memory-bytes: 179166302208
# capacity-slots: 58
# ↑ 容量律的输入：全集群 allocatable 的 CPU/内存与本渲染集的最坏同时共存容器数。
#   默认 request=limit=均等一份；没有集群的 --check 按这几行重算。
# capacity-storage-bytes: 2477916286468
# capacity-storage-max-bytes: 1003912423456
# ↑ 盘：Ready 节点 allocatable.ephemeral-storage 之和与单台最大值；
#   存储额度和单卷上限按它算，没有集群的 --check 按这两行重算。
# largest-limit-cpu-milli: 8000
# largest-limit-memory-bytes: 17179869184
# largest-limit-source: live
# ↑ 活工作负载的最大单容器 limits（准入上限必须 ≥ 它）：渲染时从连着的
#   集群量到；没有集群时按这份产物自己的首部重算，或显式给读数。
# 实测 workload-resources-json: {"cogneva":{"limits":{"cpu":"4","memory":"12Gi"},"requests":{"cpu":"230m","memory":"1104Mi"}},"cogneva-evolution":{"limits":{"cpu":"8","memory":"16Gi"},"requests":{"cpu":"2050m","memory":"3408Mi"}},"cogneva-host-ledger":{"limits":{"cpu":"100m","memory":"128Mi"},"requests":{"cpu":"10m","memory":"16Mi"}},"cogneva-registry":{"limits":{"cpu":"200m","memory":"256Mi"},"requests":{"cpu":"20m","memory":"32Mi"}},"cogneva-sandbox-executor":{"limits":{"cpu":"4","memory":"8Gi"},"requests":{"cpu":"50m","memory":"144Mi"}},"cogneva-security-gateway":{"limits":{"cpu":"500m","memory":"512Mi"},"requests":{"cpu":"10m","memory":"32Mi"}},"postgres":{"limits":{"cpu":"2","memory":"2Gi"},"requests":{"cpu":"500m","memory":"512Mi"}},"redis":{"limits":{"cpu":"500m","memory":"2Gi"},"requests":{"cpu":"100m","memory":"128Mi"}}}
# ↑ 每工作负载第一容器的活 requests/limits 读数：渲染集里不声明 resources
#   的工作负载由回路按实测抬高，这份读数就是下一次渲染要写回去的值。
resourceGovernance:
  quota:
    requestsCpu: "4"
    requestsMemory: 9Gi
    limitsCpu: "32"
    limitsMemory: 72Gi
    pods: "39"
    requestsStorage: 2308Gi
  runtimeSum:
    limitsCpu: "0"
    limitsMemory: 0Gi
  limitRange:
    defaultCpu: "1586m"
    defaultMemory: 2945Mi
    defaultRequestCpu: "1586m"
    defaultRequestMemory: 2945Mi
    maxCpu: "8"
    maxMemory: 16Gi
    pvcMaxStorage: 935Gi
  postgresMaxConnections: 213
  workloads:
    cogneva:
      requests: {cpu: "230m", memory: "1104Mi"}
      limits: {cpu: "4", memory: "12Gi"}
    cogneva-evolution:
      requests: {cpu: "2050m", memory: "3408Mi"}
      limits: {cpu: "8", memory: "16Gi"}
    cogneva-host-ledger:
      requests: {cpu: "10m", memory: "16Mi"}
      limits: {cpu: "100m", memory: "128Mi"}
    cogneva-registry:
      requests: {cpu: "20m", memory: "32Mi"}
      limits: {cpu: "200m", memory: "256Mi"}
    cogneva-sandbox-executor:
      requests: {cpu: "50m", memory: "144Mi"}
      limits: {cpu: "4", memory: "8Gi"}
    cogneva-security-gateway:
      requests: {cpu: "10m", memory: "32Mi"}
      limits: {cpu: "500m", memory: "512Mi"}
    postgres:
      requests: {cpu: "500m", memory: "512Mi"}
      limits: {cpu: "2", memory: "2Gi"}
    redis:
      requests: {cpu: "100m", memory: "128Mi"}
      limits: {cpu: "500m", memory: "2Gi"}
"#;

pub fn governance_values(profile: &str) -> Option<&'static str> {
    match profile {
        "k3s-single" => Some(GOVERNANCE_VALUES_K3S_SINGLE),
        "k3s-multi" => Some(GOVERNANCE_VALUES_K3S_MULTI),
        "k8s-standard" => Some(GOVERNANCE_VALUES_K8S_STANDARD),
        _ => None,
    }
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
