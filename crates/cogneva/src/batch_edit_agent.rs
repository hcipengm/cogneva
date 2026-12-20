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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cog_agent::ToolRegistry;
use cog_collaboration::actors::EvaluatorActor;
use cog_core::{RuntimeConfig, StateBackend as _};
use cog_orchestrator::batch_edit::{compose, fingerprint, run_loop, BatchGenerator, BatchId};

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
    let evaluator = EvaluatorActor::new(evaluator_agent);
    let mut rounds = run_loop(&root, &generator).await?;
    // Mechanical touch-point precheck is not the terminal judgement: the
    // completion review is a separate semantic call reading the tree against
    // each terminal/now/gap. When it names what is still missing, hand that
    // back to the generator and loop until the review passes or stops moving.
    let mut seen: HashSet<String> = HashSet::default();
    loop {
        let missing = completion_missing(&evaluator).await?;
        if missing.is_empty() {
            break;
        }
        if !seen.insert(fingerprint(&missing)) {
            let ids: Vec<String> = missing.iter().map(|(id, _)| id.clone()).collect();
            return Err(format!(
                "batch-edit: 完成判的缺口清单又回到了见过的状态（{}）；再问一次只会是同一份输入",
                ids.join("、")
            )
            .into());
        }
        let request = compose(&root, &missing);
        let batch = BatchId::from_ids(missing.iter().map(|(id, _)| id.clone()));
        generator.generate(&batch, &request).await?;
        rounds += 1;
        rounds += run_loop(&root, &generator).await?;
    }
    println!("batch-edit: 这一批到终态了，{rounds} 轮生成");
    Ok(())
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
async fn completion_missing(
    evaluator: &EvaluatorActor,
) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let url = std::env::var(cog_core::env::DATABASE_URL).map_err(|_| {
        format!(
            "{} 没有声明：完成判要读任务事实正本",
            cog_core::env::DATABASE_URL
        )
    })?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let backend = cog_storage::PostgresStateBackend::new(pool);
    let view = cog_collaboration::actors::ledger::load_view(Some(&backend))
        .await
        .map_err(|e| format!("完成判读不到任务事实：{e}"))?;
    let workspace = cog_collaboration::actors::ledger::declared_task_graph()
        .unwrap_or_else(|| "default".to_string());
    let tasks: HashMap<String, cog_core::Task> = backend
        .dag_get_all_tasks(&workspace)
        .await?
        .into_iter()
        .map(|task| (task.id.clone(), task))
        .collect();
    let mut missing = Vec::new();
    for item in &view.items {
        let task = tasks.get(&item.id);
        let goal = task
            .and_then(|task| {
                task.input
                    .get("goal")
                    .and_then(|value| value.as_str())
                    .or_else(|| task.input.get("task").and_then(|value| value.as_str()))
            })
            .unwrap_or_default();
        let definition = task.and_then(|task| {
            task.input
                .get("definition")
                .and_then(|value| value.as_str())
        });
        let design_docs = task.map(|task| task.design_docs.as_slice()).unwrap_or(&[]);
        let result = evaluator
            .completion_evaluation_with_design_docs(
                goal,
                std::slice::from_ref(item),
                definition,
                design_docs,
            )
            .await;
        if let Some(cause) = result.terminal_env_failure_reason() {
            return Err(format!("完成判没有答出来（{}）：{cause}", item.id).into());
        }
        if result.verdict != cog_collaboration::Verdict::Pass || result.score != Some(100) {
            let reason = if result.feedback.trim().is_empty() {
                "完成判没有通过".to_string()
            } else {
                result.feedback.clone()
            };
            missing.push((item.id.clone(), reason));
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
