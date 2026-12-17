//! Queue shape for eval cases, re-exported from the base contract so the
//! gateway and the eval component share one definition without a crate edge.
pub use cog_core::contract::eval_case_job::*;

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::contract::sandbox::{ResourceLimits, SandboxPayload};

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
            placement_site: None,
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
        assert_eq!(pod["initContainers"][0]["name"], "prepare-workspace");
        assert_eq!(
            pod["initContainers"][0]["command"][2],
            format!("mkdir -p {INPUT_DIR_PATH} {OUTPUT_DIR_PATH}")
        );
        // 最小权限的第一层：这道题不拿任何集群凭证。
        assert_eq!(pod["automountServiceAccountToken"], false);
        let container = &pod["containers"][0];
        assert_eq!(
            container["command"],
            serde_json::json!(["sh", "-c", "./run.sh"])
        );
        assert_eq!(container["workingDir"], WORKSPACE_MOUNT_PATH);
        assert_eq!(container["volumeMounts"][0]["name"], "workspace");
        let env = container["env"].as_array().expect("env list");
        let env_value = |name: &str| {
            env.iter()
                .find(|entry| entry["name"] == name)
                .and_then(|entry| entry["value"].as_str())
        };
        assert_eq!(env_value("COGNEVA_EVAL_INPUT_DIR"), Some(INPUT_DIR_PATH));
        assert_eq!(env_value("COGNEVA_EVAL_OUTPUT_DIR"), Some(OUTPUT_DIR_PATH));
        assert_eq!(
            pod["volumes"][0]["persistentVolumeClaim"]["claimName"],
            "eval-workspace-1"
        );
        assert_eq!(container["resources"]["limits"]["cpu"], "2000m");
        assert_eq!(
            container["resources"]["limits"]["ephemeral-storage"],
            format!("{}Mi", default_limits().max_disk_mb)
        );
        // 同一道题重跑两次是两个 Job：名字里带任务那一段。
        let again = untrusted_job(&case, &spec, "task-78").expect("second run builds its own Job");
        assert_ne!(job["metadata"]["name"], again["metadata"]["name"]);
    }

    #[test]
    fn a_job_request_with_a_data_site_constrains_the_scheduler_to_that_site() {
        let case = case(Isolation::Untrusted);
        let spec = JobSpec {
            namespace: "cogneva".into(),
            image: "img".into(),
            workspace_claim: "claim".into(),
            service_account: "sa".into(),
            placement_site: Some("server".into()),
        };
        let job = untrusted_job(&case, &spec, "task-site").expect("job");
        assert_eq!(
            job["spec"]["template"]["spec"]["nodeSelector"]["cogneva.site"],
            "server"
        );
        let blank = JobSpec {
            placement_site: Some("   ".into()),
            ..spec
        };
        let job = untrusted_job(&case, &blank, "task-no-site").expect("job");
        assert!(job["spec"]["template"]["spec"]
            .get("nodeSelector")
            .is_none());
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
            placement_site: None,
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
        case.workspace.rev = "--upload-pack=evil".into();
        assert_eq!(case.validate(), Err(CaseError::UnsafeWorkspaceRev));
        case.workspace.rev = "abc123".into();

        case.workspace.paths = vec![];
        assert_eq!(case.validate(), Err(CaseError::EmptyWorkspacePaths));
        case.workspace.paths = vec!["  ".into()];
        assert_eq!(case.validate(), Err(CaseError::EmptyWorkspacePaths));
        case.workspace.paths = vec!["../etc".into()];
        assert_eq!(case.validate(), Err(CaseError::UnsafeWorkspacePath));
        case.workspace.paths = vec!["/abs".into()];
        assert_eq!(case.validate(), Err(CaseError::UnsafeWorkspacePath));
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
