//! A39：一道评测题作为**队列上的一条任务**，与变更验证共用同一套队列、租约与资源账。
//!
//! 宿主上的评测臂（`cogneva eval-table`）是这道题今天的写法：它自己起容器、自己读机器、
//! 自己记账。终态没有那条臂——题面进队列，执行交给平台已有的两条路之一：
//!
//! - **可信题**（我们自己的数据集、我们自己的外壳）：进沙箱执行器的笼，与变更验证同一
//!   条执行面、同一份许可与额度账（[`SandboxRequest`] 的形状已经够用：一条命令、一份
//!   输入、一份资源上限）；
//! - **不可信题 / 异构运行时**：由平台建一个 Job（模板带 workspace、limits、timeout），
//!   不是宿主上的一支脚本。
//!
//! 这个模块只定义**题在队列上的形状**与它的判据，不碰执行器：判的是「一道题只要上队，
//! 它就必须说清工作树、时限与隔离等级」，以及「可信题的笼请求里带的是这道题的那条命令」。
//! 执行侧（谁去 `execute` 或建 Job）是调用方的组合根，本 crate 不造实现——与
//! cog-eval exec_seam 同一条分工。

use serde::{Deserialize, Serialize};

use super::sandbox::{ResourceLimits, SandboxPayload, SandboxRequest};

/// 一道题的工作树：从哪个 rev 检出、只放哪些路径进去。
///
/// 两项都必填。少一项时题面仍然跑得起来，但它跑在**别人的树**上——而那正是宿主评测臂
/// 时代最难发现的一种：表里那一行的读数看着正常，补丁却打在另一道题的 checkout 上。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRef {
    pub rev: String,
    pub paths: Vec<String>,
}

impl WorkspaceRef {
    pub fn validate(&self) -> Result<(), CaseError> {
        if self.rev.trim().is_empty() {
            return Err(CaseError::EmptyWorkspaceRev);
        }
        if self.rev.starts_with('-')
            || self
                .rev
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(CaseError::UnsafeWorkspaceRev);
        }
        if self.paths.is_empty() || self.paths.iter().all(|path| path.trim().is_empty()) {
            return Err(CaseError::EmptyWorkspacePaths);
        }
        let safe_path = |path: &str| {
            !path.is_empty()
                && path.trim() == path
                && !path.starts_with('/')
                && !path.split('/').any(|segment| segment == "..")
                && !path.contains('\0')
        };
        if !self.paths.iter().all(|path| safe_path(path)) {
            return Err(CaseError::UnsafeWorkspacePath);
        }
        Ok(())
    }
}

/// 这道题允许多少程度的不可信。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    /// 我们自己的题与外框：进沙箱执行器的笼。
    Trusted,
    /// 别人写的程式或异构运行时：平台建 Job，带 workspace/limits/timeout。
    Untrusted,
}

/// 这道题该走哪条执行路。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// 沙箱执行器的笼（与变更验证同一条执行面）。
    Cage,
    /// 平台建的 Job。
    Job,
}

/// 队列上的一道评测题。
///
/// `timeout_secs` 是这道题唯一的墙，且**必须有**：宿主评测臂时代没有这道墙，一道停住的
/// 题与一道难题在读数面上是同一个形状；队列上没有墙的任务也没有——它只会一直占着一条
/// 许可。`retries` 为 0 是合法值（不重试），不是缺省。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedCase {
    pub dataset: String,
    pub case_id: String,
    /// 在环境里起这道题的那条命令（一条，不拼第二个 shell）。
    pub entrypoint: String,
    pub workspace: WorkspaceRef,
    pub isolation: Isolation,
    pub timeout_secs: u64,
    pub retries: u32,
}

/// 一道题不成形的四种理由。每种各自成一格：合并成一格「参数不全」会让读的人回去翻代码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseError {
    /// 没有可执行的入口。
    EmptyEntrypoint,
    /// 没说自己从哪个 rev 检出。
    EmptyWorkspaceRev,
    /// rev 必须是一个普通 revision 字符串：不能像选项、不能带空白或控制字符。
    UnsafeWorkspaceRev,
    /// 没说放哪些路径进去（空列表＝一张空树，那不是这道题）。
    EmptyWorkspacePaths,
    /// 工作树路径必须留在仓库相对范围内：不能绝对路径、不能含 `..` 段。
    UnsafeWorkspacePath,
    /// 没有时限：这道题永远不会结束，也永远不会被判为停住。
    NoTimeout,
    /// 不可信的题不能进笼：隔离等级是它的身份，不是提示。
    UntrustedIsNotACage,
    /// 可信题不该被塞进 Job：它已经有一条更便宜的笼路。
    TrustedIsNotAJob,
    /// Job 没有命名空间。
    NoJobNamespace,
    /// Job 没有镜像：题面入口要在某个容器里跑。
    NoJobImage,
    /// Job 没有工作树卷：不可信的题不自己检出，平台先物化好。
    NoWorkspaceClaim,
    /// Job 没有服务账号：默认账号不是最小权限。
    NoServiceAccount,
    /// 平台任务的 task id 不能为空：环境变量与 Job 名都要指明它。
    EmptyTaskId,
}

impl QueuedCase {
    /// 这道题走哪条路。隔离等级就是全部判据，不看别的字段。
    pub fn route(&self) -> Route {
        match self.isolation {
            Isolation::Trusted => Route::Cage,
            Isolation::Untrusted => Route::Job,
        }
    }

    /// 这道题成形了没有。执行前必须问一次：不成形的题上队只会在执行器里换一种方式失败。
    pub fn validate(&self) -> Result<(), CaseError> {
        if self.entrypoint.trim().is_empty() {
            return Err(CaseError::EmptyEntrypoint);
        }
        self.workspace.validate()?;
        if self.timeout_secs == 0 {
            return Err(CaseError::NoTimeout);
        }
        Ok(())
    }

    /// 可信题的笼请求：一条命令、这份输入、这组资源上限。
    ///
    /// `task_id` 与 `agent_id` 由队列给定，不是题面的属性——同一道题被重跑两次是两个
    /// 任务，笼里那一行要按任务认，不按题认。时限不进这里：它是任务的墙（`timeout_secs`
    /// 在任务封套上），执行器只负责在笼内跑完这条命令。
    pub fn sandbox_request(
        &self,
        task_id: &str,
        agent_id: &str,
        input: serde_json::Value,
        limits: ResourceLimits,
    ) -> Result<SandboxRequest, CaseError> {
        self.validate()?;
        if self.route() != Route::Cage {
            return Err(CaseError::UntrustedIsNotACage);
        }
        Ok(SandboxRequest {
            task_id: task_id.to_string(),
            agent_id: agent_id.to_string(),
            payload: SandboxPayload::Command {
                command: self.entrypoint.clone(),
            },
            input,
            limits,
        })
    }
}

/// 不可信题那一个 Job 的部署面：谁拥有那台机器，谁决定用哪个镜像、哪块工作树卷、
/// 哪个服务账号。本模块只定义形状，缺一项就拒绝建这份清单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub namespace: String,
    /// 跑这道题的那个镜像（执行器镜像；题面的入口是容器里的命令）。
    pub image: String,
    /// 这道题的工作树落在哪个 claim 上：由平台按 [`WorkspaceRef`] 物化好再交给 Job，
    /// Job 自己不检出（不可信的题不该拿到集群凭证）。
    pub workspace_claim: String,
    /// Job 用哪个服务账号：最小权限的那个，不是默认账号。
    pub service_account: String,
    /// Optional placement site for the Job pod. When present the standard
    /// scheduler is constrained by `cogneva.site=<site>`; the queue caller
    /// derives it from site capacity and where the input lives.
    pub placement_site: Option<String>,
}

/// 不可信题的 Job 清单（`batch/v1`）。
///
/// 四样东西一起进：**workspace**（卷与工作目录）、**limits**（容器资源）、**timeout**
/// （`activeDeadlineSeconds` 就是这道题的墙）、**retries**（`backoffLimit`）。少了任何一样，
/// 「一道题在一台别人的机器上跑、跑多久、失败重几次」就不再是这道题说的，而是别人替它说的。
pub fn untrusted_job(
    case: &QueuedCase,
    spec: &JobSpec,
    task_id: &str,
) -> Result<serde_json::Value, CaseError> {
    case.validate()?;
    if case.route() != Route::Job {
        return Err(CaseError::TrustedIsNotAJob);
    }
    if spec.namespace.trim().is_empty() {
        return Err(CaseError::NoJobNamespace);
    }
    if spec.image.trim().is_empty() {
        return Err(CaseError::NoJobImage);
    }
    if spec.workspace_claim.trim().is_empty() {
        return Err(CaseError::NoWorkspaceClaim);
    }
    if spec.service_account.trim().is_empty() {
        return Err(CaseError::NoServiceAccount);
    }
    if task_id.trim().is_empty() {
        return Err(CaseError::EmptyTaskId);
    }
    let limits = default_limits();
    let container_limits = serde_json::json!({
        "cpu": format!("{}m", limits.max_cpu_millicores),
        "memory": format!("{}Mi", limits.max_memory_mb),
        "ephemeral-storage": format!("{}Mi", limits.max_disk_mb),
    });
    let node_selector = spec
        .placement_site
        .as_deref()
        .map(str::trim)
        .filter(|site| !site.is_empty())
        .map(|site| serde_json::json!({ "cogneva.site": site }));
    let mut pod_spec = serde_json::json!({
        "serviceAccountName": spec.service_account,
        // 这道题不需要调用 API：不挂 token，最小权限从"不给凭证"开始。
        // 它要的文件在 workspace 卷上，要的网络由执行环境给。
        "automountServiceAccountToken": false,
        "restartPolicy": "Never",
        "initContainers": [{
            "name": "prepare-workspace",
            "image": spec.image,
            "imagePullPolicy": "IfNotPresent",
            "command": [
                "sh",
                "-c",
                format!("mkdir -p {} {}", INPUT_DIR_PATH, OUTPUT_DIR_PATH),
            ],
            "resources": { "limits": container_limits.clone() },
            "volumeMounts": [{
                "name": "workspace",
                "mountPath": WORKSPACE_MOUNT_PATH,
            }],
        }],
        "containers": [{
            "name": "eval-case",
            "image": spec.image,
            "imagePullPolicy": "IfNotPresent",
            "workingDir": WORKSPACE_MOUNT_PATH,
            "command": ["sh", "-c", case.entrypoint.clone()],
            "env": [
                { "name": "COGNEVA_EVAL_DATASET", "value": case.dataset },
                { "name": "COGNEVA_EVAL_CASE", "value": case.case_id },
                { "name": "COGNEVA_EVAL_TASK", "value": task_id },
                { "name": EVAL_INPUT_DIR_ENV, "value": INPUT_DIR_PATH },
                { "name": EVAL_OUTPUT_DIR_ENV, "value": OUTPUT_DIR_PATH },
            ],
            "resources": { "limits": container_limits },
            "volumeMounts": [{
                "name": "workspace",
                "mountPath": WORKSPACE_MOUNT_PATH,
            }],
        }],
        "volumes": [{
            "name": "workspace",
            "persistentVolumeClaim": { "claimName": spec.workspace_claim },
        }],
    });
    if let Some(selector) = node_selector {
        pod_spec["nodeSelector"] = selector;
    }
    Ok(serde_json::json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name(case, task_id),
            "namespace": spec.namespace,
            "labels": eval_case_labels(),
        },
        "spec": {
            "backoffLimit": case.retries,
            "activeDeadlineSeconds": case.timeout_secs,
            "ttlSecondsAfterFinished": JOB_TTL_SECONDS,
            "template": {
                "metadata": {
                    "labels": eval_case_pod_labels(),
                },
                "spec": pod_spec,
            },
        },
    }))
}

/// Label key used by the platform Job selector for eval cases.
pub const APP_LABEL: &str = "app";
/// Pod identity of a platform eval Job. Kept apart from the Job-level
/// `app=eval-table` selector so NetworkPolicy peers select the workload by its
/// stable name/component labels rather than the retired host arm's label.
pub const EVAL_CASE_WORKLOAD_NAME: &str = "cogneva-eval-case";
/// Component label value for a platform eval Job pod.
pub const EVAL_CASE_COMPONENT: &str = "eval-case";
/// Environment variables handed to the eval capacity Job entrypoint.
pub const EVAL_INPUT_DIR_ENV: &str = "COGNEVA_EVAL_INPUT_DIR";
pub const EVAL_OUTPUT_DIR_ENV: &str = "COGNEVA_EVAL_OUTPUT_DIR";
/// Optional site label for placing an eval Job.
pub const EVAL_JOB_SITE_ENV: &str = "COGNEVA_EVAL_JOB_SITE";
fn eval_case_pod_labels() -> serde_json::Value {
    let mut labels = serde_json::Map::new();
    labels.insert(
        crate::topology::LABEL_NAME.to_string(),
        EVAL_CASE_WORKLOAD_NAME.into(),
    );
    labels.insert(
        crate::topology::LABEL_COMPONENT.to_string(),
        EVAL_CASE_COMPONENT.into(),
    );
    serde_json::Value::Object(labels)
}
fn eval_case_labels() -> serde_json::Value {
    let mut labels = match eval_case_pod_labels() {
        serde_json::Value::Object(map) => map,
        _ => unreachable!(),
    };
    // The platform Job selector used by the cluster NetworkPolicy and the
    // A27 acceptance reading; it is not the host eval arm's label owner.
    labels.insert(APP_LABEL.to_string(), "eval-table".into());
    serde_json::Value::Object(labels)
}

/// 一道题在容器的笼或 Job 里跑时那组资源上限的缺省。
///
/// 两项都是**界**而不是可调量：一道题拿到多少核与多少内存，是平台给它的租约的一部分；
/// 题面自己不能要更多（它值多少分与它要多少机器无关）。今晚的值与
/// [`default_limits`] 一致；要改就是改这一处。
// cap: fixed — 一道评测题在不可信容器里的资源上限形状：默认 2 核 / 默认 4 GiB 内存 / 默认 10 GiB 工作盘，题面不能自行扩大
const EVAL_CASE_CPU_MILLICORES: u32 = 2000;
// cap: fixed — 同上，一道评测题的默认内存上限
const EVAL_CASE_MEMORY_MB: u32 = 4096;
// cap: fixed — 同上，一道评测题的默认工作盘上限
const EVAL_CASE_DISK_MB: u32 = 10240;

pub fn default_limits() -> ResourceLimits {
    ResourceLimits {
        max_cpu_millicores: EVAL_CASE_CPU_MILLICORES,
        max_memory_mb: EVAL_CASE_MEMORY_MB,
        max_disk_mb: EVAL_CASE_DISK_MB,
        allow_network: false,
    }
}

/// Job 跑完留多久再回收。一天够一次表被读一遍，也不再无限占着已完成的对象。
// cap: fixed — 完成对象保留一天；一次评测表从跑完到被人读，最快也要几十分钟
pub const JOB_TTL_SECONDS: u64 = 86400;

/// 工作树挂进来的那个目录：命令的工作目录与卷的挂载点是同一个常量。
pub const WORKSPACE_MOUNT_PATH: &str = "/workspace";
/// The workspace subdirectories the platform materializes input into and reads
/// the case output from. Both live on the workspace claim, so the Job template
/// names the contract explicitly instead of leaving input/output conventions
/// implicit in the command string.
pub const INPUT_DIR_PATH: &str = "/workspace/input";
pub const OUTPUT_DIR_PATH: &str = "/workspace/output";

/// 任务号不是只取前缀：前缀相同的两次重跑（例如长 id 只差尾部）不能撞成同一个
/// Job 名，否则第二次会被认成「已经跑过」。
// cap: fixed — 48-bit hash suffix keeps the Job name unique within the 63-char DNS label limit
const JOB_NAME_HASH_BYTES: usize = 6;

/// Job 名的形状：`eval-<dataset>-<case>-<task 的一段>-<task id hash>`，只留 DNS 标签
/// 允许的字符，长度不超过 63。
///
/// 带任务片段与任务号哈希是故意的：同一道题重跑两次是两个 Job，名字撞了会让第二次
/// 被认成「已经跑过」。
fn job_name(case: &QueuedCase, task_id: &str) -> String {
    let clip = |s: &str, n: usize| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .chars()
            .take(n)
            .collect::<String>()
            .trim_end_matches('-')
            .to_string()
    };
    let digest: String = blake3::hash(task_id.as_bytes()).as_bytes()[..JOB_NAME_HASH_BYTES]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(
        "eval-{}-{}-{}-{}",
        clip(&case.dataset, 14),
        clip(&case.case_id, 18),
        clip(task_id, 8),
        digest
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_case(dataset: &str, case_id: &str) -> QueuedCase {
        QueuedCase {
            dataset: dataset.into(),
            case_id: case_id.into(),
            entrypoint: "./run.sh".into(),
            workspace: WorkspaceRef {
                rev: "abc123".into(),
                paths: vec!["src/".into()],
            },
            isolation: Isolation::Untrusted,
            timeout_secs: 600,
            retries: 0,
        }
    }

    #[test]
    fn job_names_are_dns_safe_bounded_and_distinct_for_reruns() {
        let case = queued_case("SWE/Pro", "Case With Spaces");
        let first = job_name(&case, "task-00000001");
        let second = job_name(&case, "task-00000002");
        assert_ne!(
            first, second,
            "two reruns whose task ids share a prefix must not collide"
        );
        for name in [&first, &second] {
            assert!(name.len() <= 63, "{name}");
            assert!(name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
            assert!(!name.starts_with('-') && !name.ends_with('-'), "{name}");
        }
        let punctuation = job_name(&queued_case("!!!", "???"), "---");
        assert!(punctuation.len() <= 63);
        assert!(!punctuation.ends_with('-'), "{punctuation}");
    }

    #[test]
    fn every_job_container_carries_the_contract_resource_limits() {
        let case = queued_case("swe-pro", "case-1");
        let spec = JobSpec {
            namespace: "cogneva".into(),
            image: "registry.example.invalid/eval:latest".into(),
            workspace_claim: "eval-workspace".into(),
            service_account: "cogneva-eval".into(),
            placement_site: None,
        };
        assert!(matches!(
            untrusted_job(&case, &spec, "   "),
            Err(CaseError::EmptyTaskId)
        ));
        let job = untrusted_job(&case, &spec, "task-1").unwrap();
        let spec = &job["spec"]["template"]["spec"];
        let app_limits = &spec["containers"][0]["resources"]["limits"];
        assert!(!app_limits.as_object().expect("limits").is_empty());
        assert_eq!(
            &spec["initContainers"][0]["resources"]["limits"], app_limits,
            "every container in a quota-limited namespace must declare limits"
        );
    }
}
