//! Production implementations of the cross-crate task verification contract.
//!
//! External facts are read at decision time, stored losslessly in `BodyStore`,
//! and turned into a verdict. A read failure is never collapsed into an empty
//! set: it is an environment failure, so the work remains owned and retried.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use cog_core::contract::outcome::FailureCause;
use cog_core::contract::verification::{
    TaskVerificationEvidence, TaskVerificationRegistry, TaskVerificationVerdict,
};
use cog_core::{ActiveAlertSource, BodyStore, SFError, SFResult, Task};

use crate::mainline_deployer::{
    annotation_says_nothing, ci_failed_test_names, ci_log_tail, CiNoVerdictReason, MainlineDeployer,
};

#[derive(Clone)]
pub struct ReflectionTaskVerificationRegistry {
    alerts: Option<Arc<dyn ActiveAlertSource>>,
    bodies: Option<Arc<dyn BodyStore>>,
}

impl ReflectionTaskVerificationRegistry {
    pub fn new(
        alerts: Option<Arc<dyn ActiveAlertSource>>,
        bodies: Option<Arc<dyn BodyStore>>,
    ) -> Self {
        Self { alerts, bodies }
    }
}

#[async_trait]
impl TaskVerificationRegistry for ReflectionTaskVerificationRegistry {
    async fn verify(&self, task: &Task) -> SFResult<TaskVerificationVerdict> {
        let verification = task
            .input
            .get(cog_core::INPUT_VERIFICATION)
            .ok_or_else(|| SFError::Validation("task has no verification criterion".into()))?;
        let source = verification
            .get("source")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|source| !source.is_empty())
            .ok_or_else(|| SFError::Validation("task verification has no source".into()))?;
        match source {
            "alerts:firing" => self.verify_alerts(task).await,
            "github:ci" => self.verify_github_ci(task).await,
            other => Err(SFError::Validation(format!(
                "no external verifier is published for source {other:?}"
            ))),
        }
    }
}

impl ReflectionTaskVerificationRegistry {
    async fn verify_alerts(&self, task: &Task) -> SFResult<TaskVerificationVerdict> {
        let keys = crate::signal_watcher::alert_task_keys(task);
        if keys.is_empty() {
            return Err(SFError::Validation(
                "alert verification task carries no fixed dedup keys".into(),
            ));
        }
        let bodies = self.bodies.as_ref().ok_or_else(|| {
            external_unavailable("alert verification", "BodyStore is not published")
        })?;
        let source = self.alerts.as_ref().ok_or_else(|| {
            external_unavailable("alert verification", "ActiveAlertSource is not published")
        })?;
        let alerts = source.list_active_alerts(i64::MAX).await.ok_or_else(|| {
            external_unavailable(
                "alert verification",
                "the active alert source could not be read",
            )
        })?;
        let raw = serde_json::to_vec(&alerts).map_err(|error| {
            SFError::Validation(format!(
                "firing alert snapshot cannot be serialized: {error}"
            ))
        })?;
        let body = cog_core::store_body(bodies.as_ref(), &raw).await?;
        let firing: HashSet<&str> = alerts
            .iter()
            .map(|alert| alert.dedup_key.trim())
            .filter(|key| !key.is_empty())
            .collect();
        let still_firing: Vec<String> = keys
            .iter()
            .filter(|key| firing.contains(key.as_str()))
            .cloned()
            .collect();
        let mut verdict = if still_firing.is_empty() {
            TaskVerificationVerdict::passed("every fixed alert dedup key has left the firing set")
        } else {
            TaskVerificationVerdict::waiting(format!(
                "{} fixed alert key(s) are still firing",
                still_firing.len()
            ))
        };
        verdict.evidence.push(TaskVerificationEvidence {
            source: "alerts:firing".into(),
            body,
            subject: Some(task.id.clone()),
        });
        verdict.facts = serde_json::json!({
            "required_dedup_keys": keys,
            "still_firing": still_firing,
            "firing_count": alerts.len(),
        });
        Ok(verdict)
    }

    async fn verify_github_ci(&self, task: &Task) -> SFResult<TaskVerificationVerdict> {
        let facts = GithubCiFacts::from_task(task)?;
        let bodies = self.bodies.as_ref().ok_or_else(|| {
            external_unavailable("GitHub CI verification", "BodyStore is not published")
        })?;

        let red = git_rev_parse(&facts.bare_repo, &facts.red_rev, false).await?;
        let current = git_rev_parse(&facts.bare_repo, &facts.branch, true).await?;
        if current == red {
            let mut result = TaskVerificationVerdict::waiting(format!(
                "bare {} still points at the red revision {}",
                facts.branch, facts.red_rev
            ));
            result.facts = serde_json::json!({
                "platform": facts.platform,
                "repo": facts.repo,
                "branch": facts.branch,
                "red_rev": red,
                "current_rev": current,
                "required_checks": facts.required_checks,
                "failed_checks": Vec::<String>::new(),
                "verdict": serde_json::Value::Null,
                "no_verdict_reason": "red_revision_still_current",
                "waiting_for": "branch_head_advance",
            });
            return Ok(result);
        }
        if !git_is_ancestor(&facts.bare_repo, &red, &current).await? {
            let mut result = TaskVerificationVerdict::waiting(format!(
                "bare {} advanced to {current}, which does not contain red revision {red}",
                facts.branch
            ));
            result.facts = serde_json::json!({
                "platform": facts.platform,
                "repo": facts.repo,
                "branch": facts.branch,
                "red_rev": red,
                "current_rev": current,
                "required_checks": facts.required_checks,
                "failed_checks": Vec::<String>::new(),
                "verdict": serde_json::Value::Null,
                "no_verdict_reason": "red_revision_not_ancestor",
                "waiting_for": "branch_head_contains_red",
            });
            return Ok(result);
        }

        let observation = observe_ci(
            &facts.api_base,
            &facts.repo,
            &current,
            &facts.required_checks,
            Some(bodies.as_ref()),
        )
        .await?;
        let verdict = observation.verdict;
        let reason = observation.reason;
        let mut result = match verdict {
            Some(true) => {
                if observation.pending {
                    TaskVerificationVerdict::waiting(
                        "at least one current check run is still pending",
                    )
                } else {
                    let mut missing = Vec::new();
                    let mut failing = Vec::new();
                    for name in &facts.required_checks {
                        let Some(run) = observation.selected.get(name) else {
                            missing.push(name.clone());
                            continue;
                        };
                        match run.get("conclusion").and_then(|value| value.as_str()) {
                            None => missing.push(name.clone()),
                            Some(conclusion)
                                if cog_core::contract::ci::ci_conclusion_passes(conclusion) => {}
                            Some(conclusion) => failing.push(format!("{name}={conclusion}")),
                        }
                    }
                    if !failing.is_empty() {
                        TaskVerificationVerdict::failed(format!(
                            "previously failing checks are still not green on {current}: {}",
                            failing.join(", ")
                        ))
                    } else if !missing.is_empty() {
                        TaskVerificationVerdict::waiting(format!(
                            "previously failing checks have not reported on {current}: {}",
                            missing.join(", ")
                        ))
                    } else {
                        TaskVerificationVerdict::passed(format!(
                            "GitHub CI is green on {current} and every previously failing check passed"
                        ))
                    }
                }
            }
            Some(false) => {
                let detail = if observation.failed_checks.is_empty() {
                    "the commit status is still failing".to_string()
                } else {
                    observation.failed_checks.join(", ")
                };
                TaskVerificationVerdict::failed(format!(
                    "GitHub CI is still red on {current}: {detail}"
                ))
            }
            None => {
                let label = reason
                    .map(|reason| reason.label().to_string())
                    .unwrap_or_else(|| "unknown".into());
                TaskVerificationVerdict::waiting(format!(
                    "GitHub CI has no verdict on {current} yet ({label})"
                ))
            }
        };
        result.evidence = observation.evidence;
        result.facts = serde_json::json!({
            "platform": facts.platform,
            "repo": facts.repo,
            "branch": facts.branch,
            "red_rev": red,
            "current_rev": current,
            "required_checks": facts.required_checks,
            "failed_checks": observation.failed_checks,
            "verdict": verdict,
            "no_verdict_reason": reason.map(|reason| reason.label()),
        });
        Ok(result)
    }
}

fn external_unavailable(what: &str, detail: impl std::fmt::Display) -> SFError {
    SFError::Environment {
        cause: FailureCause::ExternalFactUnavailable,
        reason: format!("{what}: {detail}"),
    }
}

struct GithubCiFacts {
    platform: String,
    repo: String,
    api_base: String,
    bare_repo: String,
    branch: String,
    red_rev: String,
    required_checks: Vec<String>,
}

impl GithubCiFacts {
    fn from_task(task: &Task) -> SFResult<Self> {
        let verification = task
            .input
            .get(cog_core::INPUT_VERIFICATION)
            .and_then(|value| value.as_object())
            .ok_or_else(|| SFError::Validation("task has no verification object".into()))?;
        let facts = verification
            .get("facts")
            .or_else(|| task.input.get("github_ci"))
            .and_then(|value| value.as_object())
            .ok_or_else(|| {
                SFError::Validation("github:ci verification has no structured facts".into())
            })?;
        let required = |key: &str| -> SFResult<String> {
            facts
                .get(key)
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| SFError::Validation(format!("github:ci facts are missing {key}")))
        };
        let platform = required("platform")?;
        if platform != "github" {
            return Err(SFError::Validation(format!(
                "github:ci verifier cannot verify platform {platform:?}"
            )));
        }
        let failed_checks = facts
            .get("failed_checks")
            .and_then(|value| value.as_array())
            .ok_or_else(|| {
                SFError::Validation("github:ci facts are missing failed_checks".into())
            })?;
        let mut required_checks = Vec::new();
        for check in failed_checks {
            let name = check
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    SFError::Validation("github:ci failed_checks contains a non-string".into())
                })?;
            let name = name.strip_prefix("github:").unwrap_or(name);
            if !required_checks.iter().any(|seen| seen == name) {
                required_checks.push(name.to_string());
            }
        }
        Ok(Self {
            platform,
            repo: required("repo")?.trim_end_matches(".git").to_string(),
            api_base: required("api_base")?,
            bare_repo: required("bare_repo")?,
            branch: required("branch")?,
            red_rev: required("red_rev")?,
            required_checks,
        })
    }
}

async fn git_rev_parse(
    bare_repo: &str,
    rev: &str,
    missing_is_environment: bool,
) -> SFResult<String> {
    let output = tokio::process::Command::new("git")
        .args(["--git-dir", bare_repo, "rev-parse", "--verify"])
        .arg(format!("{rev}^{{commit}}"))
        .output()
        .await
        .map_err(|error| {
            external_unavailable(
                "bare repository read",
                format!("could not start git: {error}"),
            )
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if missing_is_environment {
            return Err(external_unavailable(
                "bare repository read",
                format!("could not resolve {rev:?}: {stderr}"),
            ));
        }
        return Err(SFError::Validation(format!(
            "github:ci input revision {rev:?} is not a commit in {bare_repo}: {stderr}"
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return Err(SFError::Validation(format!(
            "git resolved {rev:?} to an empty revision"
        )));
    }
    Ok(text)
}

async fn git_is_ancestor(bare_repo: &str, older: &str, newer: &str) -> SFResult<bool> {
    let output = tokio::process::Command::new("git")
        .args([
            "--git-dir",
            bare_repo,
            "merge-base",
            "--is-ancestor",
            older,
            newer,
        ])
        .output()
        .await
        .map_err(|error| {
            external_unavailable(
                "bare repository read",
                format!("could not start git: {error}"),
            )
        })?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(external_unavailable(
            "bare repository read",
            format!(
                "git merge-base failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        )),
    }
}

pub(crate) struct CiObservation {
    pub verdict: Option<bool>,
    pub reason: Option<CiNoVerdictReason>,
    pub failed_checks: Vec<String>,
    pub pending: bool,
    pub selected: BTreeMap<String, serde_json::Value>,
    pub evidence: Vec<TaskVerificationEvidence>,
    pub summaries: Vec<(String, String)>,
}

/// Read one CI snapshot and collect every raw response and failing-check detail
/// from that same snapshot. The verdict and evidence cannot drift apart because
/// they are produced by one upstream observation.
pub(crate) async fn observe_ci(
    api_base: &str,
    repo: &str,
    rev: &str,
    required_checks: &[String],
    bodies: Option<&dyn BodyStore>,
) -> SFResult<CiObservation> {
    let reading = MainlineDeployer::read_ci_verdict(api_base, repo, rev).await;
    observe_ci_from_reading(api_base, repo, rev, required_checks, &reading, bodies).await
}

pub(crate) async fn observe_ci_from_reading(
    api_base: &str,
    repo: &str,
    rev: &str,
    required_checks: &[String],
    reading: &crate::mainline_deployer::CiVerdictReading,
    bodies: Option<&dyn BodyStore>,
) -> SFResult<CiObservation> {
    let mut evidence = Vec::new();
    if let Some(bodies) = bodies {
        if let Some(raw) = reading.check_runs_raw.as_deref() {
            let body = cog_core::store_body(bodies, raw).await?;
            evidence.push(TaskVerificationEvidence {
                source: "github:ci:check-runs".into(),
                body,
                subject: Some(rev.to_string()),
            });
        }
        if let Some(raw) = reading.status_raw.as_deref() {
            let body = cog_core::store_body(bodies, raw).await?;
            evidence.push(TaskVerificationEvidence {
                source: "github:ci:status".into(),
                body,
                subject: Some(rev.to_string()),
            });
        }
    }
    if reading.snapshot.verdict.is_none()
        && reading.snapshot.reason.is_none_or(|reason| {
            reason.is_absent_answer() || reason == CiNoVerdictReason::BadApiBase
        })
    {
        let label = reading
            .snapshot
            .reason
            .map(|reason| reason.label())
            .unwrap_or("no answer");
        return Err(external_unavailable(
            "GitHub CI verification",
            format!("the CI fact could not be read: {label}"),
        ));
    }

    let mut summaries = Vec::new();
    if let Some(raw) = reading.status_raw.as_deref() {
        if let Ok(status) = serde_json::from_slice::<serde_json::Value>(raw) {
            summaries.extend(status_failure_summaries(&status));
        }
    }
    let mut selected = BTreeMap::new();
    for (name, run) in &reading.snapshot.selected {
        let conclusion = run.get("conclusion").and_then(|value| value.as_str());
        let relevant = !conclusion.is_some_and(cog_core::contract::ci::ci_conclusion_passes)
            || required_checks.iter().any(|required| required == name);
        let prefetched_annotations = reading
            .annotation_raw
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, raw)| raw.as_slice());
        if relevant {
            collect_run_evidence(
                api_base,
                repo,
                rev,
                name,
                run,
                prefetched_annotations,
                bodies,
                &mut evidence,
                &mut summaries,
            )
            .await?;
        }
        selected.insert(name.clone(), run.clone());
    }
    Ok(CiObservation {
        verdict: reading.snapshot.verdict,
        reason: reading.snapshot.reason,
        failed_checks: reading.snapshot.failed_checks.clone(),
        pending: reading.snapshot.pending,
        selected,
        evidence,
        summaries,
    })
}

fn status_failure_summaries(status: &serde_json::Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let failing = matches!(
        status.get("state").and_then(|value| value.as_str()),
        Some("failure") | Some("error")
    );
    if !failing {
        return out;
    }
    if let Some(items) = status.get("statuses").and_then(|value| value.as_array()) {
        for item in items {
            let state = item
                .get("state")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            if !matches!(state, "failure" | "error") {
                continue;
            }
            let context = item
                .get("context")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|context| !context.is_empty())
                .unwrap_or("status");
            let description = item
                .get("description")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|description| !description.is_empty());
            if let Some(description) = description {
                out.push((context.to_string(), description.to_string()));
            }
        }
    }
    if out.is_empty() {
        out.push((
            "status".to_string(),
            "the commit status reports failure".to_string(),
        ));
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn collect_run_evidence(
    api_base: &str,
    repo: &str,
    rev: &str,
    name: &str,
    run: &serde_json::Value,
    prefetched_annotations: Option<&[u8]>,
    bodies: Option<&dyn BodyStore>,
    evidence: &mut Vec<TaskVerificationEvidence>,
    summaries: &mut Vec<(String, String)>,
) -> SFResult<()> {
    let Some(id) = run.get("id").and_then(|value| value.as_i64()) else {
        return Ok(());
    };
    let annotations_path = format!("/repos/{repo}/check-runs/{id}/annotations");
    let mut informative = false;
    let fetched_annotations = if prefetched_annotations.is_some() {
        None
    } else {
        MainlineDeployer::platform_get_raw(api_base, &annotations_path, cog_core::CONTENT_TYPE_JSON)
            .await
            .ok()
    };
    if let Some(raw) = prefetched_annotations.or(fetched_annotations.as_deref()) {
        if let Some(bodies) = bodies {
            let body = cog_core::store_body(bodies, raw).await?;
            evidence.push(TaskVerificationEvidence {
                source: "github:ci:annotations".into(),
                body,
                subject: Some(name.to_string()),
            });
        }
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(raw) {
            let annotations = value
                .get("annotations")
                .and_then(|value| value.as_array())
                .cloned()
                .unwrap_or_default();
            for item in &annotations {
                if item
                    .get("annotation_level")
                    .and_then(|level| level.as_str())
                    != Some("failure")
                {
                    continue;
                }
                let Some(message) = item
                    .get("message")
                    .and_then(|message| message.as_str())
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                else {
                    continue;
                };
                if !annotation_says_nothing(message) {
                    informative = true;
                }
                summaries.push((name.to_string(), message.to_string()));
            }
        }
    }
    let Some(job_id) =
        resolve_actions_job_id(api_base, repo, rev, name, run, bodies, evidence).await?
    else {
        return Ok(());
    };
    let logs_path = format!("/actions/jobs/{job_id}/logs");
    if let Ok(raw) =
        MainlineDeployer::platform_get_raw(api_base, &logs_path, cog_core::CONTENT_TYPE_JSON).await
    {
        if let Some(bodies) = bodies {
            let body = cog_core::store_body(bodies, &raw).await?;
            evidence.push(TaskVerificationEvidence {
                source: "github:ci:job-log".into(),
                body,
                subject: Some(name.to_string()),
            });
        }
        let text = String::from_utf8_lossy(&raw);
        if !informative {
            let names = ci_failed_test_names(&text);
            if !names.is_empty() {
                summaries.push((
                    name.to_string(),
                    format!("红了的测试：{}", names.join("、")),
                ));
            }
            if let Some(tail) = ci_log_tail(&text) {
                summaries.push((name.to_string(), format!("日志末尾：{tail}")));
            }
        }
    }
    Ok(())
}

async fn resolve_actions_job_id(
    api_base: &str,
    repo: &str,
    rev: &str,
    name: &str,
    run: &serde_json::Value,
    bodies: Option<&dyn BodyStore>,
    evidence: &mut Vec<TaskVerificationEvidence>,
) -> SFResult<Option<i64>> {
    let mut run_id = None;
    let mut job_id = None;
    for key in ["details_url", "html_url"] {
        if let Some(url) = run.get(key).and_then(|value| value.as_str()) {
            let (found_run, found_job) = actions_ids_from_url(url);
            run_id = run_id.or(found_run);
            job_id = job_id.or(found_job);
            if job_id.is_some() {
                break;
            }
        }
    }
    if job_id.is_some() {
        return Ok(job_id);
    }
    let Some(run_id) = run_id else {
        return Ok(None);
    };
    let path = format!("/repos/{repo}/actions/runs/{run_id}/jobs");
    let raw = match MainlineDeployer::platform_get_raw(api_base, &path, cog_core::CONTENT_TYPE_JSON)
        .await
    {
        Ok(raw) => raw,
        Err(_) => return Ok(None),
    };
    if let Some(bodies) = bodies {
        let body = cog_core::store_body(bodies, &raw).await?;
        evidence.push(TaskVerificationEvidence {
            source: "github:ci:run-jobs".into(),
            body,
            subject: Some(name.to_string()),
        });
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return Ok(None);
    };
    let jobs = value
        .get("jobs")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let chosen = jobs
        .iter()
        .filter(|job| job.get("name").and_then(|value| value.as_str()) == Some(name))
        .filter(|job| {
            job.get("head_sha")
                .and_then(|value| value.as_str())
                .is_none_or(|sha| sha == rev)
        })
        .max_by_key(|job| MainlineDeployer::check_run_freshness(job))
        .and_then(|job| job.get("id").and_then(|value| value.as_i64()));
    Ok(chosen)
}

fn actions_ids_from_url(url: &str) -> (Option<i64>, Option<i64>) {
    let parts: Vec<&str> = url.split('/').filter(|part| !part.is_empty()).collect();
    let mut run_id = None;
    let mut job_id = None;
    let mut index = 0;
    while index + 1 < parts.len() {
        if parts[index] == "actions" && parts[index + 1] == "runs" && index + 2 < parts.len() {
            run_id = parts[index + 2].parse::<i64>().ok();
        }
        if matches!(parts[index], "job" | "jobs") && index + 1 < parts.len() {
            job_id = parts[index + 1].parse::<i64>().ok();
        }
        index += 1;
    }
    (run_id, job_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use cog_core::contract::verification::{TaskVerificationRegistry, TaskVerificationState};
    use cog_core::{ActiveAlertSource, BodyStore, BodyWriter, PersistedAlert, SFResult, TaskType};
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MemoryBodies {
        next: Arc<std::sync::atomic::AtomicU32>,
        rows: Arc<Mutex<HashMap<u32, Vec<u8>>>>,
    }

    struct MemoryBodyWriter {
        oid: u32,
        rows: Arc<Mutex<HashMap<u32, Vec<u8>>>>,
        buf: Mutex<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl BodyWriter for MemoryBodyWriter {
        async fn write(&self, chunk: &[u8]) -> SFResult<()> {
            self.buf.lock().unwrap().extend_from_slice(chunk);
            Ok(())
        }

        fn oid(&self) -> u32 {
            self.oid
        }

        async fn seal(&self) -> SFResult<(String, u64)> {
            let bytes = self.buf.lock().unwrap().clone();
            let len = bytes.len() as u64;
            self.rows.lock().unwrap().insert(self.oid, bytes.clone());
            Ok((format!("{:x}", Sha256::digest(&bytes)), len))
        }

        async fn discard(&self) -> SFResult<()> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl BodyStore for MemoryBodies {
        async fn open(&self) -> SFResult<Box<dyn BodyWriter>> {
            let oid = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(Box::new(MemoryBodyWriter {
                oid,
                rows: self.rows.clone(),
                buf: Mutex::new(Vec::new()),
            }))
        }

        async fn read(&self, oid: u32) -> SFResult<Vec<u8>> {
            self.rows
                .lock()
                .unwrap()
                .get(&oid)
                .cloned()
                .ok_or_else(|| cog_core::SFError::Validation(format!("no memory body {oid}")))
        }
    }

    struct StaticAlerts {
        answer: Option<Vec<PersistedAlert>>,
    }

    #[async_trait::async_trait]
    impl ActiveAlertSource for StaticAlerts {
        async fn list_active_alerts(&self, _limit: i64) -> Option<Vec<PersistedAlert>> {
            self.answer.clone()
        }

        async fn acknowledge_alert(
            &self,
            _dedup_key: &str,
            _by: &str,
        ) -> Result<Option<chrono::DateTime<Utc>>, String> {
            Ok(None)
        }
    }

    enum FakeReply {
        Response(u16, Vec<u8>),
        Drop,
    }

    struct FakePlatform {
        base: String,
        seen: Arc<Mutex<Vec<String>>>,
    }

    async fn fake_platform(
        route: impl Fn(&str) -> FakeReply + Send + Sync + 'static,
    ) -> FakePlatform {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                while let Ok(read) = sock.read(&mut chunk).await {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let first = String::from_utf8_lossy(&request)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                recorded.lock().unwrap().push(target.clone());
                match route(&target) {
                    FakeReply::Drop => drop(sock),
                    FakeReply::Response(status, body) => {
                        let reason = match status {
                            200 => "OK",
                            404 => "Not Found",
                            _ => "Error",
                        };
                        let head = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        cog_core::ignore_lost!(sock.write_all(head.as_bytes()).await);
                        cog_core::ignore_lost!(sock.write_all(&body).await);
                        cog_core::ignore_lost!(sock.shutdown().await);
                    }
                }
            }
        });
        FakePlatform {
            base: format!("http://127.0.0.1:{port}/github"),
            seen,
        }
    }

    fn json_reply(status: u16, value: serde_json::Value) -> FakeReply {
        FakeReply::Response(status, serde_json::to_vec(&value).unwrap())
    }

    async fn git(dir: &Path, args: &[&str]) -> String {
        let output = tokio::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    struct BareCommits {
        _tmp: tempfile::TempDir,
        bare: PathBuf,
        red: String,
        green: String,
    }

    async fn bare_with_two_commits() -> BareCommits {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("origin.git");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        git(tmp.path(), &["init", "--bare", bare.to_str().unwrap()]).await;
        git(&work, &["init", "-b", "main"]).await;
        git(&work, &["config", "user.name", "test"]).await;
        git(&work, &["config", "user.email", "test@example.com"]).await;
        std::fs::write(work.join("file.txt"), "red\n").unwrap();
        git(&work, &["add", "."]).await;
        git(&work, &["commit", "-m", "red"]).await;
        let red = git(&work, &["rev-parse", "HEAD"]).await;
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]).await;
        git(&work, &["push", "origin", "main"]).await;
        std::fs::write(work.join("file.txt"), "green\n").unwrap();
        git(&work, &["add", "."]).await;
        git(&work, &["commit", "-m", "green"]).await;
        let green = git(&work, &["rev-parse", "HEAD"]).await;
        git(&work, &["push", "origin", "main"]).await;
        BareCommits {
            _tmp: tmp,
            bare,
            red,
            green,
        }
    }

    fn ci_task(base: &str, facts: &BareCommits, failed_checks: &[&str]) -> Task {
        let mut task = Task::new(
            "ci-task",
            TaskType::Custom("ci_repair".into()),
            serde_json::json!({
                cog_core::INPUT_VERIFICATION: {
                    "mode": "external",
                    "source": "github:ci",
                    "facts": {
                        "platform": "github",
                        "repo": "o/r",
                        "api_base": base,
                        "bare_repo": facts.bare.to_string_lossy(),
                        "branch": "main",
                        "red_rev": facts.red,
                        "failed_checks": failed_checks,
                    }
                }
            }),
        );
        task.terminal = "CI is green".into();
        task.now = "CI is red".into();
        task.gap = "the failing check is still red".into();
        task
    }

    #[derive(Clone)]
    struct AlertTestFixture {
        alerts: Vec<PersistedAlert>,
    }

    impl AlertTestFixture {
        fn firing(keys: &[&str]) -> Self {
            Self {
                alerts: keys
                    .iter()
                    .map(|key| PersistedAlert {
                        rule: "TestRule".into(),
                        dedup_key: (*key).to_string(),
                        severity: "warning".into(),
                        state: "firing".into(),
                        message: format!("alert {key} is firing"),
                        labels: serde_json::json!({}),
                        fired_at: Utc::now(),
                        last_seen_at: Some(Utc::now()),
                        acknowledged_at: None,
                        acknowledged_by: None,
                    })
                    .collect(),
            }
        }
    }

    fn alert_task(keys: &[&str]) -> Task {
        let mut task = Task::new(
            "alert-batch",
            TaskType::Custom("self_signal".into()),
            serde_json::json!({
                "alert_dedup_keys": keys,
                cog_core::INPUT_VERIFICATION: {
                    "mode": "external",
                    "source": "alerts:firing",
                }
            }),
        );
        task.terminal = "every alert leaves the firing set".into();
        task.now = "the alerts are firing".into();
        task.gap = "the root causes are not fixed".into();
        task
    }

    #[test]
    fn actions_job_id_comes_from_the_run_url_not_the_check_run_id() {
        assert_eq!(
            actions_ids_from_url("https://github.com/o/r/actions/runs/11/job/22"),
            (Some(11), Some(22))
        );
        assert_eq!(
            actions_ids_from_url("https://github.com/o/r/check/33"),
            (None, None)
        );
    }

    #[tokio::test]
    async fn status_only_ci_is_failed_while_red_and_passed_when_green() {
        let facts = bare_with_two_commits().await;
        let green = facts.green.clone();
        let status = Arc::new(Mutex::new("failure"));
        let status_for_server = status.clone();
        let checks = green.clone();
        let platform = fake_platform(move |path| {
            if path.ends_with(&format!("/commits/{checks}/check-runs")) {
                json_reply(200, serde_json::json!({"check_runs": []}))
            } else if path.ends_with(&format!("/commits/{checks}/status")) {
                let state = *status_for_server.lock().unwrap();
                if state == "failure" {
                    json_reply(
                        200,
                        serde_json::json!({"state": "failure", "statuses": [], "total_count": 0}),
                    )
                } else {
                    json_reply(
                        200,
                        serde_json::json!({
                            "state": "success",
                            "statuses": [{"state": "success", "context": "ci"}],
                            "total_count": 1
                        }),
                    )
                }
            } else {
                FakeReply::Response(404, b"not found".to_vec())
            }
        })
        .await;
        let bodies = Arc::new(MemoryBodies::default());
        let registry = ReflectionTaskVerificationRegistry::new(
            None,
            Some(bodies.clone() as Arc<dyn BodyStore>),
        );
        let task = ci_task(&platform.base, &facts, &[]);

        let red = registry.verify(&task).await.unwrap();
        assert_eq!(red.state, TaskVerificationState::Failed, "{}", red.reason);
        assert!(red.reason.contains("commit status is still failing"));
        assert!(red
            .evidence
            .iter()
            .any(|item| item.source == "github:ci:status"));
        assert!(!platform.seen.lock().unwrap().is_empty());

        *status.lock().unwrap() = "success";
        let green = registry.verify(&task).await.unwrap();
        assert_eq!(
            green.state,
            TaskVerificationState::Passed,
            "{}",
            green.reason
        );
        assert!(green
            .evidence
            .iter()
            .any(|item| item.source == "github:ci:status"));
    }

    #[tokio::test]
    async fn check_run_failure_seals_every_raw_response_and_job_log() {
        let facts = bare_with_two_commits().await;
        let green = facts.green.clone();
        let checks_raw = serde_json::json!({
            "check_runs": [{
                "id": 55,
                "name": "Clippy",
                "conclusion": "failure",
                "completed_at": "2026-12-31T01:02:03Z",
                "details_url": "https://github.com/o/r/actions/runs/11/job/22"
            }]
        });
        let annotations_raw = serde_json::json!({
            "annotations": [{
                "annotation_level": "failure",
                "message": "warning: unused variable in src/lib.rs"
            }]
        });
        let log_raw = b"2026-12-31T01:00:00Z error: could not compile `cog-reflection`\n".to_vec();
        let checks_for_server = green.clone();
        let checks_body = serde_json::to_vec(&checks_raw).unwrap();
        let annotations_body = serde_json::to_vec(&annotations_raw).unwrap();
        let log_body = log_raw.clone();
        let checks_reply = checks_body.clone();
        let annotations_reply = annotations_body.clone();
        let platform = fake_platform(move |path| {
            if path.ends_with(&format!("/commits/{checks_for_server}/check-runs")) {
                FakeReply::Response(200, checks_reply.clone())
            } else if path.ends_with("/check-runs/55/annotations") {
                FakeReply::Response(200, annotations_reply.clone())
            } else if path.ends_with("/actions/jobs/22/logs") {
                FakeReply::Response(200, log_body.clone())
            } else {
                FakeReply::Response(404, b"not found".to_vec())
            }
        })
        .await;
        let bodies = Arc::new(MemoryBodies::default());
        let registry = ReflectionTaskVerificationRegistry::new(
            None,
            Some(bodies.clone() as Arc<dyn BodyStore>),
        );
        let task = ci_task(&platform.base, &facts, &["github:Clippy"]);

        let verdict = registry.verify(&task).await.unwrap();
        assert_eq!(
            verdict.state,
            TaskVerificationState::Failed,
            "{}",
            verdict.reason
        );
        for (source, expected) in [
            ("github:ci:check-runs", checks_body.as_slice()),
            ("github:ci:annotations", annotations_body.as_slice()),
            ("github:ci:job-log", log_raw.as_slice()),
        ] {
            let item = verdict
                .evidence
                .iter()
                .find(|item| item.source == source)
                .unwrap_or_else(|| panic!("missing evidence source {source}"));
            let raw = bodies.read(item.body.oid).await.unwrap();
            assert_eq!(
                raw, expected,
                "raw bytes for {source} were not sealed losslessly"
            );
        }
    }

    #[tokio::test]
    async fn required_checks_wait_when_pending_missing_or_green() {
        let facts = bare_with_two_commits().await;
        let green = facts.green.clone();
        let mode = Arc::new(Mutex::new("pending"));
        let mode_for_server = mode.clone();
        let checks = green.clone();
        let platform = fake_platform(move |path| {
            if !path.ends_with(&format!("/commits/{checks}/check-runs")) {
                return FakeReply::Response(404, b"not found".to_vec());
            }
            match *mode_for_server.lock().unwrap() {
                "pending" => json_reply(
                    200,
                    serde_json::json!({"check_runs": [{
                        "id": 1,
                        "name": "Clippy",
                        "status": "in_progress",
                        "started_at": "2026-12-31T01:00:00Z"
                    }]}),
                ),
                "missing" => json_reply(
                    200,
                    serde_json::json!({"check_runs": [{
                        "id": 2,
                        "name": "Test",
                        "conclusion": "success",
                        "completed_at": "2026-12-31T01:02:03Z"
                    }]}),
                ),
                _ => json_reply(
                    200,
                    serde_json::json!({"check_runs": [{
                        "id": 3,
                        "name": "Clippy",
                        "conclusion": "success",
                        "completed_at": "2026-12-31T01:02:03Z"
                    }]}),
                ),
            }
        })
        .await;
        let bodies = Arc::new(MemoryBodies::default());
        let registry =
            ReflectionTaskVerificationRegistry::new(None, Some(bodies as Arc<dyn BodyStore>));
        let task = ci_task(&platform.base, &facts, &["Clippy"]);

        let pending = registry.verify(&task).await.unwrap();
        assert_eq!(
            pending.state,
            TaskVerificationState::Waiting,
            "{}",
            pending.reason
        );

        *mode.lock().unwrap() = "missing";
        let missing = registry.verify(&task).await.unwrap();
        assert_eq!(
            missing.state,
            TaskVerificationState::Waiting,
            "{}",
            missing.reason
        );
        assert!(missing.reason.contains("have not reported"));

        *mode.lock().unwrap() = "green";
        let green_verdict = registry.verify(&task).await.unwrap();
        assert_eq!(
            green_verdict.state,
            TaskVerificationState::Passed,
            "{}",
            green_verdict.reason
        );
    }

    #[tokio::test]
    async fn unreadable_ci_is_an_environment_failure_not_a_verdict() {
        let facts = bare_with_two_commits().await;
        for reply in [
            FakeReply::Response(500, b"upstream down".to_vec()),
            FakeReply::Drop,
        ] {
            let platform = fake_platform(move |_| match &reply {
                FakeReply::Response(code, body) => FakeReply::Response(*code, body.clone()),
                FakeReply::Drop => FakeReply::Drop,
            })
            .await;
            let bodies = Arc::new(MemoryBodies::default());
            let registry =
                ReflectionTaskVerificationRegistry::new(None, Some(bodies as Arc<dyn BodyStore>));
            let task = ci_task(&platform.base, &facts, &["Clippy"]);

            let error = registry.verify(&task).await.unwrap_err();
            assert_eq!(
                error.environment_cause(),
                Some(FailureCause::ExternalFactUnavailable)
            );
        }
    }

    #[tokio::test]
    async fn alert_verifier_waits_while_firing_and_passes_after_the_set_clears() {
        let fixture = AlertTestFixture::firing(&["a", "b"]);
        let source = Arc::new(StaticAlerts {
            answer: Some(fixture.alerts.clone()),
        });
        let bodies = Arc::new(MemoryBodies::default());
        let registry = ReflectionTaskVerificationRegistry::new(
            Some(source.clone() as Arc<dyn ActiveAlertSource>),
            Some(bodies.clone() as Arc<dyn BodyStore>),
        );
        let task = alert_task(&["a", "b"]);

        let waiting = registry.verify(&task).await.unwrap();
        assert_eq!(waiting.state, TaskVerificationState::Waiting);
        let evidence = waiting.evidence.first().expect("snapshot pointer");
        assert_eq!(evidence.source, "alerts:firing");
        assert_eq!(
            bodies.read(evidence.body.oid).await.unwrap(),
            serde_json::to_vec(&fixture.alerts).unwrap(),
            "the complete firing snapshot must be sealed losslessly"
        );

        let cleared = Arc::new(StaticAlerts {
            answer: Some(vec![]),
        });
        let cleared_registry = ReflectionTaskVerificationRegistry::new(
            Some(cleared as Arc<dyn ActiveAlertSource>),
            Some(bodies as Arc<dyn BodyStore>),
        );
        let passed = cleared_registry.verify(&task).await.unwrap();
        assert_eq!(passed.state, TaskVerificationState::Passed);
    }

    #[tokio::test]
    async fn alert_read_failure_and_missing_stores_are_environment_failures() {
        let bodies = Arc::new(MemoryBodies::default());
        let unreadable = Arc::new(StaticAlerts { answer: None });
        let registry = ReflectionTaskVerificationRegistry::new(
            Some(unreadable as Arc<dyn ActiveAlertSource>),
            Some(bodies as Arc<dyn BodyStore>),
        );
        let task = alert_task(&["a"]);
        let error = registry.verify(&task).await.unwrap_err();
        assert_eq!(
            error.environment_cause(),
            Some(FailureCause::ExternalFactUnavailable)
        );

        let source = Arc::new(StaticAlerts {
            answer: Some(AlertTestFixture::firing(&["a"]).alerts),
        });
        let no_bodies = ReflectionTaskVerificationRegistry::new(
            Some(source as Arc<dyn ActiveAlertSource>),
            None,
        );
        let error = no_bodies.verify(&task).await.unwrap_err();
        assert_eq!(
            error.environment_cause(),
            Some(FailureCause::ExternalFactUnavailable)
        );
    }
}
