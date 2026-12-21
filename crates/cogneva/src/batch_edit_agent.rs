//! `cogneva batch-edit` 的生成侧：第 5 步那个入口。
//!
//! 整批一次进模型，工具结果不完备之前不许出改动——这两件事都在
//! `cog_orchestrator::batch_edit` 里；这里只负责把「一个真能发请求、真能改树的
//! 员工」造出来，并把它交给那条循环。之前这一半是空的：命令读得懂判词、也组得出
//! 请求，但没有 agent，于是它只能报「生成器要由调用方注入」，批永远推不下去。
//!
//! 三个部件都取自与主应用**同一个构造函数**，不在这里另写一份更短的表：
//! 工具（`register_builtins`，环境类工具落在同一个执行器后端上）、模型（同一个
//! llm 路由与 http 客户端）、身份（同一个角色常量）。少一份就多一处「两个说法」。
//!
//! 走 `Agent` 而不是裸 LLM：预算、重试、调用事件、工具调用事件都在 agent 那一层。
//! 生成要的改动也从**树**里读（`Agent` 读 checkout 的入口），不采信模型自己敲出来的
//! 补丁文本——那份是「关于文件的散文」。

use std::sync::Arc;

use cog_agent::ToolRegistry;
use cog_collaboration::actors::EvaluatorActor;
use cog_core::RuntimeConfig;
use cog_orchestrator::batch_edit::{run_loop, BatchGenerator, CompletionReview};

/// 这个入口以谁的名义跑：声明在环境里，不在代码里编一个不存在的员工。
const AGENT_ID_ENV: &str = "COGNEVA_BATCH_EDITOR";

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::current_dir()?;
    // `--dry-run` 只组请求：与真跑同一份组法，模型那一半不参与。
    if std::env::args().any(|a| a == "--dry-run") {
        return cog_orchestrator::batch_edit::run_from_env().await;
    }
    let agent_id = std::env::var(AGENT_ID_ENV).map_err(|_| {
        format!("{AGENT_ID_ENV} 没有声明：这一次生成要以谁的名义跑、花销记在谁头上，得先说清楚")
    })?;
    let (llm, registry) = build_components()?;
    let generator_agent = build_agent(
        cog_core::roles::GENERATOR,
        &agent_id,
        llm.clone(),
        registry.clone(),
    );
    let evaluator_agent = build_agent(cog_core::roles::EVALUATOR, &agent_id, llm, registry);
    let generator = match crate::principle_corpus::corpus() {
        Some(corpus) => BatchGenerator::from_agent(generator_agent).with_corpus(corpus),
        None => BatchGenerator::from_agent(generator_agent),
    };
    let gate = CompletionGate {
        evaluator: EvaluatorActor::new(evaluator_agent),
    };
    let rounds = run_loop(&root, &generator, &gate).await?;
    println!("batch-edit: 这一批到终态了，{rounds} 轮生成");
    Ok(())
}

struct CompletionGate {
    evaluator: EvaluatorActor,
}

#[async_trait::async_trait]
impl CompletionReview for CompletionGate {
    async fn missing(&self) -> Result<Vec<(String, String)>, String> {
        completion_missing(&self.evaluator)
            .await
            .map_err(|error| error.to_string())
    }
}

/// 造出这一次生成/完成判用的员工：同一个执行器后端、同一批内建工具、同一个模型入口。
fn build_agent(
    role: &str,
    agent_id: &str,
    llm: Arc<dyn cog_core::LlmClient>,
    registry: ToolRegistry,
) -> Arc<dyn cog_core::Agent> {
    Arc::new(
        cog_agent::Agent::new(
            RuntimeConfig {
                agent_id: agent_id.to_string(),
                role: role.to_string(),
                ..Default::default()
            },
            llm,
        )
        .with_tools(registry),
    )
}

/// 语义完成判：读任务事实里的终态/现在/差距与设计文档引用，判树是否已到终态。
/// 返回仍不成立的条目与理由；判者自身没答出来是环境错误，不折成对作品的缺口。
fn gap_reasons(
    result: &cog_collaboration::EvaluationResult,
    items: &[cog_core::contract::ledger_item::LedgerItem],
) -> Vec<(String, String)> {
    let main_verdicts = result
        .details
        .as_ref()
        .and_then(|details| details.get("verdicts").or(Some(details)))
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let verifier_verdicts = result
        .details
        .as_ref()
        .and_then(|details| details.get("verifier_verdicts"))
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut gaps = Vec::new();
    for item in items {
        let reason_for = |verdicts: &[serde_json::Value]| -> Option<String> {
            verdicts.iter().find_map(|verdict| {
                if verdict.get("id").and_then(|id| id.as_str()) == Some(item.id.as_str())
                    && verdict.get("ok").and_then(|ok| ok.as_bool()) == Some(false)
                {
                    verdict
                        .get("reason")
                        .and_then(|reason| reason.as_str())
                        .map(str::to_string)
                } else {
                    None
                }
            })
        };
        let mut reasons = Vec::new();
        if let Some(reason) = reason_for(&main_verdicts) {
            reasons.push(reason);
        }
        if let Some(reason) = reason_for(&verifier_verdicts) {
            reasons.push(format!("verifier: {reason}"));
        }
        if reasons.is_empty() {
            if main_verdicts.is_empty() && verifier_verdicts.is_empty() {
                let fallback = if result.feedback.trim().is_empty() {
                    "完成判没有通过".to_string()
                } else {
                    result.feedback.clone()
                };
                reasons.push(fallback);
            } else {
                continue;
            }
        }
        gaps.push((item.id.clone(), reasons.join("; ")));
    }
    gaps
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A change's content identity: paths plus added/removed lines, without the
/// base revision, index lines, hunk headers or surrounding context. Rebase
/// onto a new base therefore keeps the same fingerprint when the edit is the
/// same edit.
fn normalized_change_fingerprint(diff: &str) -> String {
    let mut current = String::new();
    let mut by_path: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            if let Some((a, b)) = rest.split_once(" b/") {
                current = if a == b { a.to_string() } else { b.to_string() };
                by_path.entry(current.clone()).or_default();
            }
            continue;
        }
        if current.is_empty() {
            continue;
        }
        if line.starts_with("+++ ") || line.starts_with("--- ") {
            continue;
        }
        if line.starts_with('+') || line.starts_with('-') {
            by_path
                .entry(current.clone())
                .or_default()
                .push(line.to_string());
        }
    }
    let mut canonical = String::new();
    for (path, lines) in by_path {
        canonical.push_str(&path);
        canonical.push('\n');
        for line in lines {
            canonical.push_str(&line);
            canonical.push('\n');
        }
    }
    sha256_hex(canonical.as_bytes())
}

/// Fingerprint the working tree's change against `base`, including untracked
/// files as whole additions. `None` when the git reads fail (measured absence,
/// never treated as an empty change).
fn working_tree_change_fingerprint(base: &str, tree: &std::path::Path) -> Option<String> {
    let diff = std::process::Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["diff", "--no-color", "--unified=0", base, "--"])
        .output()
        .ok()?;
    if !diff.status.success() {
        return None;
    }
    let mut text = String::from_utf8_lossy(&diff.stdout).to_string();
    let untracked = std::process::Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["ls-files", "--others", "--exclude-standard"])
        .output()
        .ok()?;
    if !untracked.status.success() {
        return None;
    }
    for path in String::from_utf8_lossy(&untracked.stdout).lines() {
        let path = path.trim();
        if path.is_empty() {
            continue;
        }
        let bytes = std::fs::read(tree.join(path)).ok()?;
        text.push_str(&format!("diff --git a/{path} b/{path}\n"));
        for line in String::from_utf8_lossy(&bytes).lines() {
            text.push('+');
            text.push_str(line);
            text.push('\n');
        }
    }
    Some(normalized_change_fingerprint(&text))
}

/// Reuse a stored completion_review verdict only when it was made for this
/// exact terminal text and this exact change content fingerprint.
fn reusable_completion_verdict(
    task_result: Option<&serde_json::Value>,
    terminal: &str,
    change_fingerprint: Option<&str>,
) -> Option<(bool, String)> {
    let verdict = task_result?.get("completion_review")?;
    let terminal_hash = sha256_hex(terminal.as_bytes());
    if verdict.get("terminal_sha256").and_then(|v| v.as_str()) != Some(terminal_hash.as_str()) {
        return None;
    }
    if change_fingerprint.is_none()
        || verdict.get("change_fingerprint").and_then(|v| v.as_str()) != change_fingerprint
    {
        return None;
    }
    let ok = verdict.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let reason = verdict
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("completion review failed")
        .to_string();
    Some((ok, reason))
}

async fn completion_missing(
    evaluator: &EvaluatorActor,
) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    use cog_collaboration::actors::ledger;

    let mut backend: Option<Arc<dyn cog_core::StateBackend>> = None;
    let mut round_events: Option<Arc<dyn cog_core::RoundEvents>> = None;
    if let Ok(url) = std::env::var(cog_core::env::DATABASE_URL) {
        match sqlx::PgPool::connect(&url).await {
            Ok(pool) => {
                let writer =
                    std::env::var("COGNEVA_WRITER").unwrap_or_else(|_| "worker".to_string());
                round_events = Some(Arc::new(cog_storage::RoundEventStore::new(
                    pool.clone(),
                    writer,
                )));
                backend = Some(Arc::new(cog_storage::PostgresStateBackend::new(pool)));
            }
            Err(error) => {
                tracing::warn!(%error, "完成判连不上任务图数据库；按文件台账模式继续");
            }
        }
    }
    let view = ledger::load_view(backend.as_deref())
        .await
        .map_err(|e| format!("完成判读不到任务事实：{e}"))?;
    // 轮次的正本是事件流：开着的那一轮带着批次和开轮时的 code_rev。没有事件流
    // 连接时才退回旧的 git 记录读面。
    let (batch_ids, round_base_rev): (std::collections::HashSet<String>, Option<String>) =
        if let Some(events) = round_events.as_ref() {
            match events
                .current()
                .await
                .map_err(|e| format!("完成判读不到事件流里的轮次：{e}"))?
            {
                Some(round) => (
                    round.batch.into_iter().collect(),
                    (!round.code_rev.is_empty()).then_some(round.code_rev),
                ),
                None => return Err("完成判读不到开着的一轮或它的批次".into()),
            }
        } else {
            (
                view.round_repo
                    .as_deref()
                    .and_then(ledger::active_round_batch)
                    .ok_or_else(|| "完成判读不到开着的一轮或它的批次".to_string())?,
                view.round_repo
                    .as_deref()
                    .and_then(ledger::active_round_code_rev),
            )
        };
    let selected: Vec<cog_core::contract::ledger_item::LedgerItem> = view
        .items
        .iter()
        .filter(|item| item.is_in_batch() && batch_ids.contains(&item.id))
        .cloned()
        .collect();
    let selected_ids: std::collections::HashSet<&str> =
        selected.iter().map(|item| item.id.as_str()).collect();
    let unresolved: Vec<String> = batch_ids
        .iter()
        .filter(|id| {
            !selected_ids.contains(id.as_str())
                && !view.reached.contains(*id)
                && !view.exempt.contains(*id)
        })
        .cloned()
        .collect();
    if !unresolved.is_empty() {
        return Err(format!(
            "轮书批次里的条目在台账里找不到（既不在批次也不在已达/豁免）：{}",
            unresolved.join("、")
        )
        .into());
    }
    if selected.is_empty() {
        return Ok(Vec::new());
    }

    // 编辑改完验证的防空跑机械闸：从开轮时的 code_rev 到当前树必须存在
    // 真实代码改动（diff 或未跟踪新文件）。没有改动不调用 evaluator、不进入
    // 验证；直接把这些条目以 no_edit 缺口交回编辑循环。
    if let Some(ref base) = round_base_rev {
        let tree = std::env::current_dir().map_err(|e| format!("读不到当前工作树：{e}"))?;
        let diff = std::process::Command::new("git")
            .arg("-C")
            .arg(&tree)
            .args(["diff", "--name-only", base.as_str()])
            .output();
        let untracked = std::process::Command::new("git")
            .arg("-C")
            .arg(&tree)
            .args(["ls-files", "--others", "--exclude-standard"])
            .output();
        if let (Ok(diff), Ok(untracked)) = (diff, untracked) {
            if diff.status.success()
                && untracked.status.success()
                && diff.stdout.iter().all(|b| b.is_ascii_whitespace())
                && untracked.stdout.iter().all(|b| b.is_ascii_whitespace())
            {
                return Ok(selected
                    .iter()
                    .map(|item| {
                        (
                            item.id.clone(),
                            "no_edit: 没有真实代码编辑改动；先编辑树，不调用完成判".to_string(),
                        )
                    })
                    .collect());
            }
        }
    }

    let task_graph_mode = view.origin.starts_with("任务图 ");
    let selected_cells: Vec<(String, String, String)> = selected
        .iter()
        .map(|item| (item.id.clone(), item.terminal.clone(), item.now.clone()))
        .collect();
    let current_change_fingerprint = round_base_rev.as_deref().and_then(|base| {
        let tree = std::env::current_dir().ok()?;
        working_tree_change_fingerprint(base, &tree)
    });
    let mut missing: Vec<(String, String)> = Vec::new();
    let mut evaluated_ids: std::collections::HashSet<String> = Default::default();
    type CompletionGroup = (
        String,
        Option<String>,
        Vec<cog_core::DesignDocRef>,
        Vec<cog_core::contract::ledger_item::LedgerItem>,
    );
    let mut groups: std::collections::BTreeMap<String, CompletionGroup> =
        std::collections::BTreeMap::new();
    for item in selected {
        let mut goal = String::new();
        let mut definition: Option<String> = None;
        let mut design_docs = Vec::new();
        if task_graph_mode {
            let backend = backend
                .as_deref()
                .ok_or_else(|| "任务图台账需要数据库连接，完成判读不到设计文档".to_string())?;
            let workspace = ledger::declared_task_graph()
                .ok_or_else(|| "任务图台账没有声明工作区".to_string())?;
            let task = backend
                .dag_get_task(&workspace, &item.id)
                .await
                .map_err(|e| format!("完成判读不到任务 {}：{e}", item.id))?
                .ok_or_else(|| {
                    format!("完成判在任务图工作区 {workspace} 里找不到任务 {}", item.id)
                })?;
            goal = task
                .input
                .get("goal")
                .and_then(|value| value.as_str())
                .or_else(|| task.input.get("task").and_then(|value| value.as_str()))
                .unwrap_or_default()
                .to_string();
            if goal.is_empty() {
                goal = task.terminal.clone();
            }
            definition = task
                .input
                .get("definition")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            design_docs = task.design_docs.clone();
            // 验证结论绑 (task_id, 终态哈希, 变更内容指纹)：同一变更（rebase 后
            // 新增/删除行不变）直接复用结论，不重新调用 evaluator。
            if let Some((ok, reason)) = reusable_completion_verdict(
                task.result.as_ref(),
                &item.terminal,
                current_change_fingerprint.as_deref(),
            ) {
                if !ok {
                    missing.push((item.id.clone(), reason));
                }
                continue;
            }
        }
        let key = format!(
            "{goal}\u{0}{}\u{0}{}",
            definition.as_deref().unwrap_or_default(),
            serde_json::to_string(&design_docs)?
        );
        let entry = groups
            .entry(key)
            .or_insert_with(|| (goal, definition, design_docs, Vec::new()));
        entry.3.push(item);
    }

    for (goal, definition, design_docs, items) in groups.into_values() {
        for item in &items {
            evaluated_ids.insert(item.id.clone());
        }
        let result = evaluator
            .completion_evaluation_with_design_docs(
                &goal,
                &items,
                definition.as_deref(),
                &design_docs,
            )
            .await;
        if let Some(cause) = result.terminal_env_failure_reason() {
            return Err(format!("完成判没有答出来：{cause}").into());
        }
        if result.verdict != cog_collaboration::Verdict::Pass || result.score != Some(100) {
            missing.extend(gap_reasons(&result, &items));
        }
    }
    if task_graph_mode {
        if let (Some(backend), Some(workspace)) =
            (backend.as_deref(), ledger::declared_task_graph())
        {
            // 编辑改完验证的收口只由这一处写者落任务事实；结论对照本轮已评估的
            // 条目写，缓存复用或未参与本组的条目不再重写。
            for (id, terminal, old_now) in &selected_cells {
                if !evaluated_ids.contains(id) {
                    continue;
                }
                let failure = if missing.is_empty() {
                    None
                } else {
                    missing
                        .iter()
                        .find(|(missing_id, _)| missing_id == id)
                        .map(|(_, reason)| reason.clone())
                };
                let (ok, now, gap, reason) = match failure {
                    Some(reason) => (false, old_now.as_str(), reason.clone(), reason),
                    None if missing.is_empty() => (
                        true,
                        terminal.as_str(),
                        String::new(),
                        "terminal holds after edit".to_string(),
                    ),
                    None => continue,
                };
                let verdict = serde_json::json!({
                    "kind": "completion_review",
                    "ok": ok,
                    "reason": reason,
                    "terminal": terminal,
                    "terminal_sha256": sha256_hex(terminal.as_bytes()),
                    "change_fingerprint": current_change_fingerprint,
                });
                backend
                    .record_edit_completion(
                        &workspace,
                        id,
                        now,
                        &gap,
                        ok,
                        &verdict,
                        cog_core::roles::EVALUATOR,
                    )
                    .await
                    .map_err(|e| format!("编辑改完验证结论写不进任务 {id}：{e}"))?;
            }
        }
    }
    Ok(missing)
}
/// 造出模型入口与内建工具，供生成者与完成判者共用。
fn build_components(
) -> Result<(Arc<dyn cog_core::LlmClient>, ToolRegistry), Box<dyn std::error::Error>> {
    let config = crate::config_loader::load();
    let system = &config.system;
    let backend = cog_extension::executor_backend(system.sandbox_executor_url.clone())?;
    let agent_loop = cog_agent::AgentLoopConfig::load()?;
    let registry = cog_agent::ToolRegistry::new()
        .with_sandbox_backend(backend.clone())
        .with_guardrail(cog_guardrail::build_default_guardrail(Arc::new(
            cog_guardrail::InMemoryAuditRecorder::new(),
        )));
    // HTTP 客户端按「尽力而为」建：建不出来只少 `http_request` 一个工具，生成照跑。
    let http_config = cog_net::HttpClientConfig::load();
    let http_client: Option<Arc<dyn cog_core::HttpClient>> = match &http_config {
        Ok(config) => match cog_net::ReqwestHttpClient::from_config(config) {
            Ok(client) => Some(Arc::new(client)),
            Err(e) => {
                tracing::warn!(error = %e, "batch-edit: no HTTP client; http_request is not offered");
                None
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "batch-edit: no HTTP client; http_request is not offered");
            None
        }
    };
    // 生成那一路是一次 LLM 流，不能用带短交换整体期限的普通客户端（见
    // `StreamingHttpClient`）：同一份 `http_client` 配置，只去掉整体期限。
    let llm_http_client = http_config
        .as_ref()
        .ok()
        .and_then(|config| cog_net::build_streaming_client(config).ok())
        .map(|client| {
            cog_core::StreamingHttpClient(Arc::new(cog_net::ReqwestHttpClient::new(client)))
        });
    let llm_request_timeout_secs = http_config.as_ref().ok().map(|config| config.timeout_secs);
    cog_agent::tools::builtins::register_builtins(
        &registry,
        cog_agent::tools::builtins::BuiltinInputs {
            http_client: http_client.clone(),
            metrics: None,
            memory_api_base: agent_loop.memory_api_base.clone(),
            external_archive_threshold_chars: agent_loop.external_archive_threshold_chars,
            message_backend: None,
            agent_registry: None,
            web_search_base: agent_loop.web_search_base.clone(),
            web_search_fallback_base: agent_loop.web_search_fallback_base.clone(),
            web_fetch_base: agent_loop.web_fetch_base.clone(),
            sandbox_backend: Some(backend),
            message_events: None,
            intent_events: None,
        },
    );

    let routing = cog_llm::LLMRoutingConfig::load()?;
    let capacity = cog_llm::TuningConfig::load()
        .map(|t| t.stream_capacity)
        .unwrap_or_default();
    let max_tokens = system.anthropic_default_max_tokens;
    let llm = cog_llm::plugin::build_llm_provider(
        capacity,
        max_tokens,
        &routing,
        llm_http_client,
        llm_request_timeout_secs,
    )?;
    // 与主应用同一条观测路径：每一笔调用在把流交回下游之前写一行（任务、主体、模型、
    // 用量）。存储由插件在 init 时挂上；这个进程里没挂时只剩进程内计数——那是这一
    // 模式的事实，不在这里另写一份账。
    let llm: Arc<dyn cog_core::LlmClient> =
        Arc::new(cog_llm::observed::ObservedLlmClient::new(llm));

    Ok((llm, registry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_collaboration::EvaluationResult;
    use cog_collaboration::Verdict;

    fn item(id: &str) -> cog_core::contract::ledger_item::LedgerItem {
        cog_core::contract::ledger_item::LedgerItem {
            id: id.to_string(),
            terminal: "终态".into(),
            now: "现在".into(),
            gap: "差距".into(),
            state: Default::default(),
        }
    }

    #[test]
    fn a_group_failure_returns_only_the_items_whose_verdict_failed() {
        let result = EvaluationResult {
            verdict: Verdict::Fail,
            feedback: "B: still missing".into(),
            score: Some(50),
            criteria: Vec::new(),
            details: Some(serde_json::json!({
                "verdicts": [
                    {"id": "A", "ok": true, "reason": "done"},
                    {"id": "B", "ok": false, "reason": "still missing"}
                ]
            })),
        };
        let gaps = gap_reasons(&result, &[item("A"), item("B")]);
        assert_eq!(gaps, vec![("B".to_string(), "still missing".to_string())]);
    }

    #[test]
    fn change_fingerprint_ignores_base_and_hunk_headers_but_not_edited_lines() {
        let old_base = "diff --git a/src/x.rs b/src/x.rs\nindex 111..222\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -1,3 +1,3 @@\n context\n-old\n+new\n";
        let new_base = "diff --git a/src/x.rs b/src/x.rs\nindex 333..444\n--- a/src/x.rs\n+++ b/src/x.rs\n@@ -40,3 +40,3 @@\n context\n-old\n+new\n";
        assert_eq!(
            normalized_change_fingerprint(old_base),
            normalized_change_fingerprint(new_base)
        );
        let changed = old_base.replace("+new", "+different");
        assert_ne!(
            normalized_change_fingerprint(old_base),
            normalized_change_fingerprint(&changed)
        );
    }

    #[test]
    fn a_stored_verdict_is_reused_only_for_the_same_terminal_and_change() {
        let terminal = "终态";
        let fp = "abcd";
        let result = serde_json::json!({
            "completion_review": {
                "ok": false,
                "reason": "缺的是 X",
                "terminal_sha256": sha256_hex(terminal.as_bytes()),
                "change_fingerprint": fp,
            }
        });
        assert_eq!(
            reusable_completion_verdict(Some(&result), terminal, Some(fp)),
            Some((false, "缺的是 X".to_string()))
        );
        assert!(reusable_completion_verdict(Some(&result), terminal, Some("other")).is_none());
        assert!(reusable_completion_verdict(Some(&result), "别的终态", Some(fp)).is_none());
        assert!(reusable_completion_verdict(Some(&result), terminal, None).is_none());
    }

    #[test]
    fn a_verifier_failure_is_appended_to_its_item_reason() {
        let result = EvaluationResult {
            verdict: Verdict::Fail,
            feedback: String::new(),
            score: Some(100),
            criteria: Vec::new(),
            details: Some(serde_json::json!({
                "verdicts": [{"id": "A", "ok": true, "reason": "main ok"}],
                "verifier_verdicts": [{"id": "A", "ok": false, "reason": "doc mismatch"}]
            })),
        };
        let gaps = gap_reasons(&result, &[item("A")]);
        assert_eq!(
            gaps,
            vec![("A".to_string(), "verifier: doc mismatch".to_string())]
        );
    }
}
