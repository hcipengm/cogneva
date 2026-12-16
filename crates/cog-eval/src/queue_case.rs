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
//! [`crate::exec_seam`] 同一条分工。

use serde::{Deserialize, Serialize};

use cog_core::contract::sandbox::{ResourceLimits, SandboxPayload, SandboxRequest};

/// 一道题的工作树：从哪个 rev 检出、只放哪些路径进去。
///
/// 两项都必填。少一项时题面仍然跑得起来，但它跑在**别人的树**上——而那正是宿主评测臂
/// 时代最难发现的一种：表里那一行的读数看着正常，补丁却打在另一道题的 checkout 上。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRef {
    pub rev: String,
    pub paths: Vec<String>,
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
    /// 没说放哪些路径进去（空列表＝一张空树，那不是这道题）。
    EmptyWorkspacePaths,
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
        if self.workspace.rev.trim().is_empty() {
            return Err(CaseError::EmptyWorkspaceRev);
        }
        if self.workspace.paths.is_empty()
            || self.workspace.paths.iter().all(|p| p.trim().is_empty())
        {
            return Err(CaseError::EmptyWorkspacePaths);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn case(isolation: Isolation) -> QueuedCase {
        QueuedCase {
            dataset: "swe-pro".into(),
            case_id: "case-1".into(),
            entrypoint: "./run.sh".into(),
            workspace: WorkspaceRef {
                rev: "abc123".into(),
                paths: vec!["src/".into()],
            },
            isolation,
            timeout_secs: 600,
            retries: 0,
        }
    }

    fn limits() -> ResourceLimits {
        ResourceLimits {
            max_cpu_millicores: 2000,
            max_memory_mb: 4096,
            max_disk_mb: 10240,
            allow_network: false,
        }
    }

    /// 可信题走笼，笼请求里带的是这道题的那条命令、那份输入与那组上限。
    ///
    /// 判「带过去的是同一件事」而不是「请求建出来了」：命令拼错、输入丢掉、上限退回默认，
    /// 三种都是笼里能跑、读数却不对的形状。
    #[test]
    fn a_trusted_case_becomes_the_cage_call_for_that_case() {
        let case = case(Isolation::Trusted);
        assert_eq!(case.route(), Route::Cage);
        let input = serde_json::json!({ "problem": "fix it" });
        let req = case
            .sandbox_request("task-9", "worker-a", input.clone(), limits())
            .expect("trusted case builds a cage request");
        assert_eq!(req.task_id, "task-9");
        assert_eq!(req.agent_id, "worker-a");
        assert_eq!(req.input, input);
        // 逐字段比：`SandboxRequest` 没有 `PartialEq`，而这一条要判的正是每个上限都
        // 原样带过去，不是「请求建出来了」。
        assert_eq!(req.limits.max_cpu_millicores, 2000);
        assert_eq!(req.limits.max_memory_mb, 4096);
        assert_eq!(req.limits.max_disk_mb, 10240);
        assert!(!req.limits.allow_network);
        match req.payload {
            SandboxPayload::Command { command } => assert_eq!(command, "./run.sh"),
            other => panic!("可信题应走一条命令，实际是 {other:?}"),
        }
    }

    /// 不可信题的 Job 带着四样东西：工作树卷与工作目录、资源上限、这道题的墙（
    /// `activeDeadlineSeconds`）、重试次数（`backoffLimit`）。少一样，这道题就跑在
    /// 「别人替它说的机器、时长、次数」上。
    #[test]
    fn an_untrusted_case_becomes_a_job_that_carries_its_tree_limits_wall_and_retries() {
        let mut case = case(Isolation::Untrusted);
        case.retries = 2;
        case.timeout_secs = 900;
        let spec = JobSpec {
            namespace: "cogneva".into(),
            image: "registry/cogneva:eval".into(),
            workspace_claim: "eval-workspace-1".into(),
            service_account: "cogneva-eval".into(),
        };
        let job = untrusted_job(&case, &spec, "task-77").expect("an untrusted case builds a Job");
        assert_eq!(job["apiVersion"], "batch/v1");
        assert_eq!(job["kind"], "Job");
        assert_eq!(job["metadata"]["namespace"], "cogneva");
        assert_eq!(job["spec"]["activeDeadlineSeconds"], 900);
        assert_eq!(job["spec"]["backoffLimit"], 2);
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["restartPolicy"], "Never");
        assert_eq!(pod["serviceAccountName"], "cogneva-eval");
        // 最小权限的第一层：这道题不拿任何集群凭证。
        assert_eq!(pod["automountServiceAccountToken"], false);
        let container = &pod["containers"][0];
        assert_eq!(
            container["command"],
            serde_json::json!(["sh", "-c", "./run.sh"])
        );
        assert_eq!(container["workingDir"], WORKSPACE_MOUNT_PATH);
        assert_eq!(container["volumeMounts"][0]["name"], "workspace");
        assert_eq!(
            pod["volumes"][0]["persistentVolumeClaim"]["claimName"],
            "eval-workspace-1"
        );
        assert_eq!(container["resources"]["limits"]["cpu"], "2000m");
        // 同一道题重跑两次是两个 Job：名字里带任务那一段。
        let again = untrusted_job(&case, &spec, "task-78").expect("second run builds its own Job");
        assert_ne!(job["metadata"]["name"], again["metadata"]["name"]);
    }

    /// 部署面的四个缺失各有一格；可信题也不该被塞进 Job。
    #[test]
    fn the_job_builder_names_each_missing_part_and_refuses_a_trusted_case() {
        let untrusted = case(Isolation::Untrusted);
        let good = JobSpec {
            namespace: "cogneva".into(),
            image: "img".into(),
            workspace_claim: "claim".into(),
            service_account: "sa".into(),
        };
        let blank = |f: fn(&mut JobSpec)| {
            let mut s = good.clone();
            f(&mut s);
            s
        };
        assert_eq!(
            untrusted_job(&untrusted, &blank(|s| s.namespace = " ".into()), "t").err(),
            Some(CaseError::NoJobNamespace)
        );
        assert_eq!(
            untrusted_job(&untrusted, &blank(|s| s.image = "".into()), "t").err(),
            Some(CaseError::NoJobImage)
        );
        assert_eq!(
            untrusted_job(&untrusted, &blank(|s| s.workspace_claim = "".into()), "t").err(),
            Some(CaseError::NoWorkspaceClaim)
        );
        assert_eq!(
            untrusted_job(&untrusted, &blank(|s| s.service_account = "".into()), "t").err(),
            Some(CaseError::NoServiceAccount)
        );
        assert_eq!(
            untrusted_job(&case(Isolation::Trusted), &good, "t").err(),
            Some(CaseError::TrustedIsNotAJob)
        );
    }

    /// 不可信的题不进笼：它走 Job，而 Job 的 workspace/limits/timeout 由平台建。
    #[test]
    fn an_untrusted_case_is_refused_by_the_cage_route() {
        let case = case(Isolation::Untrusted);
        assert_eq!(case.route(), Route::Job);
        assert_eq!(
            case.sandbox_request("task-1", "worker-a", serde_json::json!({}), limits())
                .err(),
            Some(CaseError::UntrustedIsNotACage)
        );
    }

    /// 四种不成形各有一格，且互不遮蔽：填上前一个之后下一个才暴露。
    #[test]
    fn each_malformed_case_names_its_own_missing_field() {
        let mut case = case(Isolation::Trusted);
        case.entrypoint = "  ".into();
        assert_eq!(case.validate(), Err(CaseError::EmptyEntrypoint));
        case.entrypoint = "./run.sh".into();

        case.workspace.rev = "".into();
        assert_eq!(case.validate(), Err(CaseError::EmptyWorkspaceRev));
        case.workspace.rev = "abc123".into();

        case.workspace.paths = vec![];
        assert_eq!(case.validate(), Err(CaseError::EmptyWorkspacePaths));
        case.workspace.paths = vec!["  ".into()];
        assert_eq!(case.validate(), Err(CaseError::EmptyWorkspacePaths));
        case.workspace.paths = vec!["src/".into()];

        case.timeout_secs = 0;
        assert_eq!(case.validate(), Err(CaseError::NoTimeout));
        case.timeout_secs = 600;

        assert_eq!(case.validate(), Ok(()));
    }

    /// 题在队列上的线上形状是稳定的：字段名进的是任务载荷，改名会让已排队的题读不出来。
    #[test]
    fn the_wire_shape_of_a_queued_case_is_pinned() {
        let json = serde_json::to_value(case(Isolation::Untrusted)).expect("serialize");
        let object = json.as_object().expect("an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "case_id",
                "dataset",
                "entrypoint",
                "isolation",
                "retries",
                "timeout_secs",
                "workspace"
            ]
        );
        assert_eq!(object["isolation"], serde_json::json!("untrusted"));
        let back: QueuedCase = serde_json::from_value(json).expect("round trip");
        assert_eq!(back, case(Isolation::Untrusted));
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
    let limits = default_limits();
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
                    "labels": eval_case_labels(),
                },
                "spec": {
                    "serviceAccountName": spec.service_account,
                    // 这道题不需要调用 API：不挂 token，最小权限从"不给凭证"开始。
                    // 它要的文件在 workspace 卷上，要的网络由执行环境给。
                    "automountServiceAccountToken": false,
                    "restartPolicy": "Never",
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
                        ],
                        "resources": {
                            "limits": {
                                "cpu": format!("{}m", limits.max_cpu_millicores),
                                "memory": format!("{}Mi", limits.max_memory_mb),
                            },
                        },
                        "volumeMounts": [{
                            "name": "workspace",
                            "mountPath": WORKSPACE_MOUNT_PATH,
                        }],
                    }],
                    "volumes": [{
                        "name": "workspace",
                        "persistentVolumeClaim": { "claimName": spec.workspace_claim },
                    }],
                },
            },
        },
    }))
}

fn eval_case_labels() -> serde_json::Value {
    let mut labels = serde_json::Map::new();
    labels.insert(
        cog_core::topology::LABEL_NAME.to_string(),
        "cogneva-eval-case".into(),
    );
    labels.insert(
        cog_core::topology::LABEL_COMPONENT.to_string(),
        "eval-case".into(),
    );
    // The platform Job selector used by the cluster NetworkPolicy and the
    // A27 acceptance reading; it is not the host eval arm's label owner.
    labels.insert("app".to_string(), "eval-table".into());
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
const JOB_TTL_SECONDS: u64 = 86400;

/// 工作树挂进来的那个目录：命令的工作目录与卷的挂载点是同一个常量。
pub const WORKSPACE_MOUNT_PATH: &str = "/workspace";

/// Job 名的形状：`eval-<dataset>-<case>-<task 的一段>`，只留 DNS 标签允许的字符。
///
/// 带任务那一段是故意的：同一道题重跑两次是两个 Job，名字撞了会让第二次被认成
/// 「已经跑过」。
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
    format!(
        "eval-{}-{}-{}",
        clip(&case.dataset, 20),
        clip(&case.case_id, 24),
        clip(task_id, 10)
    )
}
