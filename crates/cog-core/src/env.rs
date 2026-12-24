//! Names the platform sets in the environment and more than one crate reads.
//!
//! A name is a contract between whoever sets it (the chart, a supervisor, the
//! installer) and whoever reads it. Two crates that each spell the name
//! themselves are two contracts that happen to look the same today; rename one
//! and the other keeps reading a variable nobody sets. `env::var` answers a
//! missing name with `Err`, and nearly every caller turns that into the default
//! it would have used anyway -- so the knob quietly stops working, and the
//! reading is indistinguishable from "no one configured it".
//!
//! Only names read from more than one crate live here. A name read in one place
//! is that place's business, and moving it here would grow this crate for no
//! shared fact. The path overrides (`COGNEVA_DATA_DIR`, `COGNEVA_CONFIG_PATH`,
//! `COGNEVA_APP_DIR`) are declared next to the paths themselves in
//! [`cog_core::paths`].
//!
//! `gate`: `crates/cogneva/tests/env_names_are_declared_once_test.rs` counts how
//! many production lines spell each name and fails on any second one.

/// The database the process stores everything in. Read by storage, by
/// observability's own alert/usage/skip stores, and by the CLI's backup and
/// governance commands.
pub const DATABASE_URL: &str = "COGNEVA_DATABASE_URL";

/// 归档事实对象的前缀（`<prefix>/<YYYY-MM>.ndjson`）。归档命令与读冷段的订阅
/// 各读一次：两处写法不同就会搬到没人读的键上，续读看起来像「没有更早的事实」。
pub const FACT_ARCHIVE_PREFIX: &str = "COGNEVA_FACT_ARCHIVE_PREFIX";
/// 没配置 [`FACT_ARCHIVE_PREFIX`] 时归档落点与读冷段共用的目录。
// cap: fixed — 归档对象布局约定：`facts/` 目录下按月一份 `YYYY-MM.ndjson`
// keep: 删掉后写归档与读冷段对不上目录，旧游标续读读不到冷段
pub const DEFAULT_FACT_ARCHIVE_PREFIX: &str = "facts/";

/// Measured recovery-point objective for backup jobs; shared by the renderer and backup runner.
pub const BACKUP_RPO_SECONDS: &str = "COGNEVA_BACKUP_RPO_SECONDS";

/// Override path to the landing-evidence gate script; the deployer reads it
/// and the exact-revision runner clears it before judging a pinned tree.
pub const LANDING_EVIDENCE_SCRIPT: &str = "COGNEVA_LANDING_EVIDENCE_SCRIPT";

/// 读数面与投影重建读的那个 Prometheus 地址。
pub const PROMETHEUS_URL: &str = "COGNEVA_PROMETHEUS_URL";

/// This pod's own name, as the cluster gave it. Identity and change execution
/// both need it to answer "am I the pod that was asked".
pub const POD_NAME: &str = "COGNEVA_POD_NAME";

/// What this process calls itself in the records other processes read.
///
/// Two crates have to agree on this or the agreement is worthless: the agent
/// runtime writes it into every registration, and the roster keeper reads it
/// back to answer "does somebody else already serve this name". A pod name
/// first -- a rollout replaces pods, so that is the value that changes when the
/// process does -- and the host name for a process the cluster does not name.
///
/// An empty value counts as absent. The chart leaves `COGNEVA_POD_NAME` in
/// place, empty, on a workload that has no pod identity; read as a value it
/// makes every such process claim the same name, which is the collision this
/// exists to tell apart.
///
/// The lookups are the caller's, not this function's: both names are already
/// read by crates outside the base for their own reasons (`COGNEVA_POD_NAME` by
/// change execution, `HOSTNAME` by the alert store and the process census), and
/// `core_boundary_contract_test` fails when one variable has an owner on both
/// sides of the boundary. What has to agree between the two callers is the order
/// and the fallback; the reading stays where the policy lives, which is the same
/// shape `Config::from_lookup` takes.
pub fn process_identity(lookup: impl Fn(&str) -> Option<String>) -> String {
    let non_empty = |name: &str| lookup(name).filter(|value| !value.is_empty());
    non_empty(POD_NAME)
        .or_else(|| non_empty("HOSTNAME"))
        .unwrap_or_else(|| "local".to_string())
}

/// The node this process runs on.
///
/// Injected by the chart into every workload. The host readings and the process
/// census attach it to what they report so a row can be traced back to a
/// machine; a second spelling would leave one of them reporting an empty node,
/// and an empty node reads as "this reading is not from anywhere" rather than
/// as "the variable moved".
pub const NODE_NAME: &str = "COGNEVA_NODE_NAME";

/// The image the process is running, injected into every workload.
///
/// Backup and registry-backup record it in their manifests so a restore can say
/// which revision produced the archive. Both commands and the renderer that
/// schedules them read this one name.
pub const IMAGE_REF: &str = "COGNEVA_IMAGE_REF";
/// The single delivery image reference input (all cogneva containers share it).
pub const DELIVERY_IMAGE: &str = "COGNEVA_IMAGE";

/// The writer registry's backup job: the root it archives, the claim it mounts,
/// the id its object key comes from, and the object-store prefix.
///
/// The renderer sets these and the `registry-backup` command reads them; a
/// second spelling on either side is a backup that writes to one key and a
/// restore that looks under another.
pub const REGISTRY_BACKUP_ROOT: &str = "COGNEVA_REGISTRY_BACKUP_ROOT";
pub const REGISTRY_BACKUP_CLAIM: &str = "COGNEVA_REGISTRY_BACKUP_CLAIM";
pub const REGISTRY_BACKUP_ID: &str = "COGNEVA_REGISTRY_BACKUP_ID";
pub const REGISTRY_BACKUP_PREFIX: &str = "COGNEVA_REGISTRY_BACKUP_PREFIX";

/// The fingerprint the installer injects. Agent naming and repository identity
/// both read it; absent, each falls back to something that only holds until the
/// next rollout, which is exactly what the fingerprint exists to stop.
pub const INSTANCE_FINGERPRINT: &str = "COGNEVA_INSTANCE_FINGERPRINT";

/// The deployment profile the configuration is selected for. The installer asks
/// it before deploying; the loader and the watcher read the same value to pick
/// which section of the document applies.
pub const RUN_ENV: &str = "COGNEVA_ENV";

/// The name of the deployment this process belongs to, as the manifest gives
/// it. Every retention loop that writes its readings into a table several
/// deployments share puts it on the row, so a row can say which deployment's
/// declaration it is.
///
/// Read by the checkpoint capacity sweep, the prompt-and-response archive's
/// retention and the task event archive's retention. A second spelling would
/// leave one of them publishing under an empty name, which the store reads as
/// "not from anywhere" and answers with whichever deployment wrote last —
/// exactly the confusion the label exists to prevent.
pub const DEPLOYMENT_NAME_ENV: &str = "COGNEVA_DEPLOYMENT_NAME";

/// Where a backup run puts the package it just wrote when somebody asked for
/// that package by hand, so the process serving the web UI can offer it.
///
/// Two parties have to agree on this name and neither writes the other's code:
/// the export Job the API creates carries it as an env value, and the API reads
/// the directory it names to list and stream what came back. A second spelling
/// would mean the Job writes where nobody looks -- and "no packages to
/// download" is exactly what a directory nobody writes looks like.
pub const BACKUP_PUBLISH_DIR: &str = "COGNEVA_BACKUP_PUBLISH_DIR";

/// The passphrase a backup package is encrypted under.
///
/// Set by whoever schedules the run and read by two crates: the binary that
/// encrypts the package, and the gateway that starts an export with it. A second
/// spelling would leave one side looking for a variable nobody sets, and both
/// sides report that as "no passphrase given" — which is also how a run that
/// should be encrypted but is not would look.
pub const BACKUP_PACKAGE_KEY: &str = "COGNEVA_BACKUP_PACKAGE_KEY";

/// The Redis the gateway keeps sessions and rate limits in.
///
/// The gateway dials it; the config loader maps this name to
/// `dag_executor.redis_url` so the same declaration reaches the executor. A
/// second spelling would let the loader document a variable the gateway no
/// longer reads, and both sides answer a missing name with their own default --
/// one process on a fresh server, the other on one holding nothing.
pub const REDIS_URL: &str = "COGNEVA_REDIS_URL";

/// 逗号分隔的哨兵地址（`host:port`）。配了它，redis 客户端每次建连都先问哨兵
/// 谁是主；名字只在这里拼一次，两个消费者（存储面与流面）读同一个常量。
pub const REDIS_SENTINELS: &str = "COGNEVA_REDIS_SENTINELS";

/// 哨兵表里给这个集群的主起的名字（默认 `cogneva-master`）。
pub const REDIS_MASTER_NAME: &str = "COGNEVA_REDIS_MASTER_NAME";

/// How often the gateway refreshes a contributor's OAuth token, and how close to
/// expiry it starts.
///
/// Read by the gateway that refreshes, and mapped to config keys by the loader
/// that documents what is tunable. Two spellings would leave the knob listed as
/// tunable while the refresh kept its built-in interval.
pub const CONTRIBUTION_OAUTH_REFRESH_INTERVAL_SECS: &str =
    "COGNEVA_CONTRIBUTION_OAUTH_REFRESH_INTERVAL_SECS";
pub const CONTRIBUTION_OAUTH_REFRESH_THRESHOLD_SECS: &str =
    "COGNEVA_CONTRIBUTION_OAUTH_REFRESH_THRESHOLD_SECS";

/// The repository the GitOps side clones: the gateway serves it as the project
/// repo, the puller reads it as its source of truth.
pub const GITOPS_REPO_URL: &str = "COGNEVA_GITOPS_REPO_URL";

/// The secret the platform's own webhook callers sign with.
///
/// Written by the gateway's secret writer, verified by the GitHub/Gitee plugin,
/// and read by the gateway into its own config. Three readers that must agree on
/// one name: a second spelling verifies against nothing, and every signature
/// fails as "invalid signature" rather than as "this secret is not the one being
/// written".
pub const WEBHOOK_INTERNAL_SECRET: &str = "COGNEVA_WEBHOOK_INTERNAL_SECRET";

/// The secret upstream webhooks are signed with, as the plugin declares it and
/// the gateway reads it.
pub const GITHUB_WEBHOOK_SECRET: &str = "COGNEVA_GITHUB_WEBHOOK_SECRET";

/// How often the LLM upstream pool is checked for health.
///
/// The gateway reads it into its pool config; the supervisor's own pool check
/// reads the same number. Two defaults would let the two checks drift to
/// different intervals while both look configured.
pub const LLM_POOL_CHECK_SECS: &str = "COGNEVA_LLM_POOL_CHECK_SECS";

/// Where the git proxy in front of upstream hosting listens.
///
/// The reflection side resolves it when it clones through the proxy; the gateway
/// serves it as the project repo endpoint. A second spelling would point one of
/// them at an address nobody is serving.
pub const GIT_PROXY_BASE: &str = "COGNEVA_GIT_PROXY_BASE";

/// The commit a build was made from, and how far it sits from the last release.
///
/// Two binaries name these and neither can read the other's constant: the
/// builder injects them into the compile of the main binary, and the deployer
/// passes them into the build it starts. A second spelling would leave an image
/// stamped with a name nobody set -- and an unstamped image answers `unknown`,
/// which reads exactly like a build that genuinely had no `.git`.
pub const GIT_REVISION: &str = "COGNEVA_GIT_REVISION";
pub const VERSION_ID: &str = "COGNEVA_VERSION_ID";

/// The log level the gateway's subscriber reads before falling back to
/// `RUST_LOG`.
///
/// The gateway reads it; the config loader maps it to `app.log_level` so the
/// same declaration reaches the main application. Two spellings would let the
/// loader advertise a level variable the gateway no longer consults, and both
/// sides answer "unset" by picking their own default.
pub const LOG_LEVEL: &str = "COGNEVA_LOG_LEVEL";

/// The workspace a task row belongs to.
///
/// The configuration loader maps it to `dag_executor.workspace_id`, and the
/// agent tools that file work read it to stamp the row. A second spelling would
/// let a filed row land in a workspace no listing reads, and an empty one is
/// indistinguishable from "this deployment has no workspace".
pub const WORKSPACE_ID: &str = "COGNEVA_WORKSPACE_ID";

// Shared environment names the renderer and the runtime read.
pub const ALERTMANAGER_WEBHOOK_URL: &str = "COGNEVA_ALERTMANAGER_WEBHOOK_URL";
pub const ALERTMANAGER_EMAIL_RECIPIENTS: &str = "COGNEVA_ALERTMANAGER_EMAIL_RECIPIENTS";
pub const ALERTMANAGER_EMAIL_SMTP_HOST: &str = "COGNEVA_ALERTMANAGER_EMAIL_SMTP_HOST";
pub const ALERTMANAGER_EMAIL_SMTP_PORT: &str = "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PORT";
pub const ALERTMANAGER_EMAIL_SMTP_USERNAME: &str = "COGNEVA_ALERTMANAGER_EMAIL_SMTP_USERNAME";
pub const ALERTMANAGER_EMAIL_FROM: &str = "COGNEVA_ALERTMANAGER_EMAIL_FROM";
pub const ALERTMANAGER_EMAIL_USE_TLS: &str = "COGNEVA_ALERTMANAGER_EMAIL_USE_TLS";
pub const ALERTMANAGER_EMAIL_SUBJECT_TEMPLATE: &str = "COGNEVA_ALERTMANAGER_EMAIL_SUBJECT_TEMPLATE";
pub const ALERTMANAGER_SLACK_WEBHOOK_URL: &str = "COGNEVA_ALERTMANAGER_SLACK_WEBHOOK_URL";
pub const ALERTMANAGER_SLACK_CHANNEL: &str = "COGNEVA_ALERTMANAGER_SLACK_CHANNEL";
pub const APP_NAME: &str = "COGNEVA_APP_NAME";
pub const APP_VERSION: &str = "COGNEVA_APP_VERSION";
pub const BACKUP_ETCD_SNAPSHOT_DIR: &str = "COGNEVA_BACKUP_ETCD_SNAPSHOT_DIR";
pub const BACKUP_EXTRA_DATA_ROOTS: &str = "COGNEVA_BACKUP_EXTRA_DATA_ROOTS";
pub const BACKUP_GIT_REMOTE_DIR: &str = "COGNEVA_BACKUP_GIT_REMOTE_DIR";
pub const BACKUP_OFFSITE_DIR: &str = "COGNEVA_BACKUP_OFFSITE_DIR";
pub const BACKUP_OFFSITE_STATE_DIR: &str = "COGNEVA_BACKUP_OFFSITE_STATE_DIR";
pub const BACKUP_SEAWEEDFS_DIR: &str = "COGNEVA_BACKUP_SEAWEEDFS_DIR";
pub const EVOLUTION_LEASE_MODE: &str = "COGNEVA_EVOLUTION_LEASE_MODE";
pub const CONSUMER_GROUP: &str = "COGNEVA_CONSUMER_GROUP";
pub const DB_PROVIDER: &str = "COGNEVA_DB_PROVIDER";
pub const GRAFANA_URL: &str = "COGNEVA_GRAFANA_URL";
pub const HTTP_PORT: &str = "COGNEVA_HTTP_PORT";
pub const LLM_ORIGIN: &str = "COGNEVA_LLM_ORIGIN";
pub const LOKI_ENABLED_ENV: &str = "COGNEVA_LOKI_ENABLED";
pub const LOKI_ENDPOINT_ENV: &str = "COGNEVA_LOKI_ENDPOINT";
pub const ROLLOUT_JOB_CPU_LIMIT: &str = "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_LIMIT";
pub const ROLLOUT_JOB_CPU_REQUEST: &str = "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_CPU_REQUEST";
pub const ROLLOUT_JOB_MEMORY_LIMIT: &str = "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_LIMIT";
pub const ROLLOUT_JOB_MEMORY_REQUEST: &str = "COGNEVA_MAINLINE_DEPLOYER_ROLLOUT_JOB_MEMORY_REQUEST";
pub const MEDIA_PROVIDER: &str = "COGNEVA_MEDIA_PROVIDER";
pub const METRICS_PORT: &str = "COGNEVA_METRICS_PORT";
pub const NAMESPACE: &str = "COGNEVA_NAMESPACE";
/// The derived NATS stream replication factor; Qdrant collections use the same
/// member count so a vector collection never asks for more replicas than the
/// stateful pair has.
pub const NATS_STREAM_REPLICAS: &str = "COGNEVA_NATS_STREAM_REPLICAS";
pub const NOTIFICATION_DINGTALK_URL: &str = "COGNEVA_NOTIFICATION_DINGTALK_URL";
pub const NOTIFICATION_FEISHU_URL: &str = "COGNEVA_NOTIFICATION_FEISHU_URL";
pub const NOTIFICATION_WEBHOOK_URL: &str = "COGNEVA_NOTIFICATION_WEBHOOK_URL";
pub const NOTIFICATION_WECHAT_WORK_URL: &str = "COGNEVA_NOTIFICATION_WECHAT_WORK_URL";
pub const PG_PROVIDER: &str = "COGNEVA_PG_PROVIDER";
pub const PG_SHARING_PROCESSES: &str = "COGNEVA_PG_SHARING_PROCESSES";
pub const QDRANT_HTTP_URL: &str = "COGNEVA_QDRANT_HTTP_URL";
pub const SECURITY_GATEWAY_BASE: &str = "COGNEVA_SECURITY_GATEWAY_BASE";
pub const STORAGE_PROVIDER: &str = "COGNEVA_STORAGE_PROVIDER";
pub const WEB_DIR: &str = "COGNEVA_WEB_DIR";
pub const WS_PORT: &str = "COGNEVA_WS_PORT";
// Platform environment names used by the workload shapes; declared once here.
// Other crates read these constants rather than repeating the literal.
pub const ENV_ADMIN_PASSWORD: &str = "COGNEVA_ADMIN_PASSWORD";
/// Base64 ed25519 verifying key for sealed principle writebacks.
pub const PRINCIPLE_VERIFY_KEY_B64: &str = "COGNEVA_PRINCIPLE_VERIFY_KEY_B64";
/// Expected key id for sealed principle writebacks.
pub const PRINCIPLE_KEY_ID: &str = "COGNEVA_PRINCIPLE_KEY_ID";
pub const ENV_AGENT_GROUP: &str = "COGNEVA_AGENT_GROUP";
pub const ENV_ALERTMANAGER_EMAIL_SMTP_PASSWORD: &str = "COGNEVA_ALERTMANAGER_EMAIL_SMTP_PASSWORD";
pub const ENV_CLAIM_STORE_METRICS_URL: &str = "COGNEVA_CLAIM_STORE_METRICS_URL";
pub const ENV_CLICKHOUSE_BASE_URL: &str = "COGNEVA_CLICKHOUSE_BASE_URL";
pub const ENV_CLICKHOUSE_DATABASE: &str = "COGNEVA_CLICKHOUSE_DATABASE";
pub const ENV_CLICKHOUSE_ENABLED: &str = "COGNEVA_CLICKHOUSE_ENABLED";
pub const ENV_CLICKHOUSE_PASSWORD: &str = "COGNEVA_CLICKHOUSE_PASSWORD";
pub const ENV_CLICKHOUSE_TABLE: &str = "COGNEVA_CLICKHOUSE_TABLE";
pub const ENV_CLICKHOUSE_USERNAME: &str = "COGNEVA_CLICKHOUSE_USERNAME";
pub const ENV_CLUSTER_NAME: &str = "COGNEVA_CLUSTER_NAME";
pub const ENV_CREDENTIAL_LOOP_OWNER: &str = "COGNEVA_CREDENTIAL_LOOP_OWNER";
pub const ENV_DECOMPOSITION_ORPHAN_WATCH_ENABLED: &str =
    "COGNEVA_DECOMPOSITION_ORPHAN_WATCH_ENABLED";
pub const ENV_GATEWAY_GIT_IDENTITY_REPO: &str = "COGNEVA_GATEWAY_GIT_IDENTITY_REPO";
pub const ENV_GATEWAY_GIT_MIRROR_ENABLED: &str = "COGNEVA_GATEWAY_GIT_MIRROR_ENABLED";
pub const ENV_GATEWAY_GIT_MIRROR_ROOT: &str = "COGNEVA_GATEWAY_GIT_MIRROR_ROOT";
pub const ENV_GATEWAY_GIT_SSH_KEY: &str = "COGNEVA_GATEWAY_GIT_SSH_KEY";
pub const ENV_GITEE_OAUTH_CLIENT_ID: &str = "COGNEVA_GITEE_OAUTH_CLIENT_ID";
pub const ENV_GITEE_OAUTH_CLIENT_SECRET: &str = "COGNEVA_GITEE_OAUTH_CLIENT_SECRET";
pub const ENV_GITEE_OAUTH_REDIRECT_URI: &str = "COGNEVA_GITEE_OAUTH_REDIRECT_URI";
pub const ENV_GITEE_TOKEN: &str = "COGNEVA_GITEE_TOKEN";
pub const ENV_GITEE_WEBHOOK_TOKEN: &str = "COGNEVA_GITEE_WEBHOOK_TOKEN";
pub const ENV_GITHUB_APP_ID: &str = "COGNEVA_GITHUB_APP_ID";
pub const ENV_GITHUB_APP_INSTALLATION_ID: &str = "COGNEVA_GITHUB_APP_INSTALLATION_ID";
pub const ENV_GITHUB_APP_KEY: &str = "COGNEVA_GITHUB_APP_KEY";
pub const ENV_GITHUB_OAUTH_CLIENT_ID: &str = "COGNEVA_GITHUB_OAUTH_CLIENT_ID";
pub const ENV_GITHUB_OAUTH_CLIENT_SECRET: &str = "COGNEVA_GITHUB_OAUTH_CLIENT_SECRET";
pub const ENV_GITHUB_TOKEN: &str = "COGNEVA_GITHUB_TOKEN";
pub const ENV_GITOPS_ENABLED: &str = "COGNEVA_GITOPS_ENABLED";
pub const ENV_GITOPS_METRICS_URL: &str = "COGNEVA_GITOPS_METRICS_URL";
pub const ENV_GRAFANA_PASSWORD: &str = "COGNEVA_GRAFANA_PASSWORD";
pub const ENV_JWT_SECRET: &str = "COGNEVA_JWT_SECRET";
pub const ENV_LLM_POOL_MIN_HEALTHY: &str = "COGNEVA_LLM_POOL_MIN_HEALTHY";
pub const ENV_LLM_UPSTREAMS: &str = "COGNEVA_LLM_UPSTREAMS";
pub const ENV_MEMORY_ENABLED: &str = "COGNEVA_MEMORY_ENABLED";
pub const ENV_MEMORY_LOAD_EMBEDDING_MODEL: &str = "COGNEVA_MEMORY_LOAD_EMBEDDING_MODEL";
pub const ENV_MEMORY_LOAD_RERANKER_MODEL: &str = "COGNEVA_MEMORY_LOAD_RERANKER_MODEL";
pub const ENV_NPM_REGISTRY: &str = "COGNEVA_NPM_REGISTRY";
pub const ENV_OUTWARD_QUERIES: &str = "COGNEVA_OUTWARD_QUERIES";
pub const ENV_PROCESS_REPORT_URL: &str = "COGNEVA_PROCESS_REPORT_URL";
pub const ENV_REGISTRY_SITE_CACHE_IMAGE: &str = "COGNEVA_REGISTRY_SITE_CACHE_IMAGE";
pub const ENV_REGISTRY_SITE_CONTROLLER: &str = "COGNEVA_REGISTRY_SITE_CONTROLLER";
pub const ENV_REGISTRY_SITE_GC_RESOURCES_JSON: &str = "COGNEVA_REGISTRY_SITE_GC_RESOURCES_JSON";
pub const ENV_REGISTRY_SITE_LABEL: &str = "COGNEVA_REGISTRY_SITE_LABEL";
pub const ENV_REGISTRY_SITE_NODEPORT_RANGE: &str = "COGNEVA_REGISTRY_SITE_NODEPORT_RANGE";
pub const ENV_REGISTRY_SITE_PORT: &str = "COGNEVA_REGISTRY_SITE_PORT";
pub const ENV_REGISTRY_SITE_RESOURCES_JSON: &str = "COGNEVA_REGISTRY_SITE_RESOURCES_JSON";
pub const ENV_REGISTRY_SITE_ROOT_DIR: &str = "COGNEVA_REGISTRY_SITE_ROOT_DIR";
pub const ENV_REGISTRY_SITE_STORAGE: &str = "COGNEVA_REGISTRY_SITE_STORAGE";
pub const ENV_REGISTRY_SITE_STORAGE_CLASS: &str = "COGNEVA_REGISTRY_SITE_STORAGE_CLASS";
pub const ENV_REGISTRY_SITE_WALKER_IMAGE: &str = "COGNEVA_REGISTRY_SITE_WALKER_IMAGE";
pub const ENV_REGISTRY_SITE_WALKER_PORT: &str = "COGNEVA_REGISTRY_SITE_WALKER_PORT";
pub const ENV_REGISTRY_SITE_WALKER_RESOURCES_JSON: &str =
    "COGNEVA_REGISTRY_SITE_WALKER_RESOURCES_JSON";
pub const ENV_REGISTRY_SITE_WRITER: &str = "COGNEVA_REGISTRY_SITE_WRITER";
pub const WRITER: &str = "COGNEVA_WRITER";
pub const ENV_SELF_EVOLUTION_EXECUTOR_ENABLED: &str = "COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED";
pub const ENV_SG_AUDITED_LLM_PORT: &str = "COGNEVA_SG_AUDITED_LLM_PORT";
pub const ENV_SG_AUDITED_MAX_BODY_BYTES: &str = "COGNEVA_SG_AUDITED_MAX_BODY_BYTES";
pub const ENV_SG_EGRESS_PORT: &str = "COGNEVA_SG_EGRESS_PORT";
pub const ENV_SG_LLM_PORT: &str = "COGNEVA_SG_LLM_PORT";
pub const ENV_SG_METRICS_PORT: &str = "COGNEVA_SG_METRICS_PORT";
pub const ENV_SG_SEARCH_FALLBACK_UPSTREAMS: &str = "COGNEVA_SG_SEARCH_FALLBACK_UPSTREAMS";
pub const ENV_SG_WEBHOOK_PORT: &str = "COGNEVA_SG_WEBHOOK_PORT";
pub const ENV_TASK_FACE_SOURCES: &str = "COGNEVA_TASK_FACE_SOURCES";
pub const ENV_TEST_DATABASE_URL: &str = "COGNEVA_TEST_DATABASE_URL";
pub const ENV_TEST_REDIS_URL: &str = "COGNEVA_TEST_REDIS_URL";
pub const ENV_WEBHOOK_FORWARD_URL: &str = "COGNEVA_WEBHOOK_FORWARD_URL";
pub const ENV_WEB_FETCH_BASE: &str = "COGNEVA_WEB_FETCH_BASE";
pub const ENV_WEB_SEARCH_FALLBACK_BASE: &str = "COGNEVA_WEB_SEARCH_FALLBACK_BASE";

#[cfg(test)]
mod tests {
    use super::*;

    /// The two callers agree on this value; the order and the fallback are what
    /// they are agreeing on, so each branch is judged rather than the happy path
    /// alone. An empty pod name is the case the chart actually produces -- a
    /// workload with no pod identity gets the variable, empty -- and read as a
    /// value it would name every such process the same.
    #[test]
    fn the_identity_prefers_the_pod_and_treats_empty_as_absent() {
        let from = |pod: Option<&str>, host: Option<&str>| {
            let pod = pod.map(str::to_string);
            let host = host.map(str::to_string);
            process_identity(|name| match name {
                v if v == POD_NAME => pod.clone(),
                "HOSTNAME" => host.clone(),
                other => panic!("read a name that is not part of the agreement: {other}"),
            })
        };

        assert_eq!(
            from(Some("cogneva-worker-aaa-0"), Some("node-a")),
            "cogneva-worker-aaa-0",
            "a pod name names this process and the host names the machine"
        );
        assert_eq!(
            from(Some(""), Some("node-a")),
            "node-a",
            "an empty pod name is absent, not a name"
        );
        assert_eq!(
            from(None, Some("")),
            "local",
            "no name at all still names one process rather than an empty string"
        );
    }
}
