//! End-to-end tests for self-review output revision and execution archiving.
//!
//! Covers:
//! 1. `SelfReviewConfig` enabled → Generator/Planner output is replaced by the
//!    revised text returned from the self-review loop.
//! 2. `CollaborationExecutor` archives successful executions into the
//!    `KnowledgeBackend` in the background.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use cog_collaboration::actors::{EvaluatorActor, GeneratorActor, ModeratorActor, PlannerActor};
use cog_collaboration::CollaborationExecutor;
use cog_core::{
    Agent, AgentManager, AgentState, FailurePattern, ImplementationExample, InboxMessage,
    KnowledgeBackend, KnowledgeEntry, LlmClient, SelfReviewConfig, SelfReviewResult, Task,
    TaskDecompositionPattern, TaskExecutionRecord, TaskResult, WorkerInfo,
};

// ---------------------------------------------------------------------------
// MockAgent
// ---------------------------------------------------------------------------

/// Mock agent returning a canned `prompt` response and, when configured, a
/// revised output from `review_and_revise`.
struct MockAgent {
    response: serde_json::Value,
    revised: Option<String>,
    review_calls: Arc<Mutex<u32>>,
}

impl MockAgent {
    fn new(response: serde_json::Value) -> Self {
        Self {
            response,
            revised: None,
            review_calls: Arc::new(Mutex::new(0)),
        }
    }

    fn with_revision(response: serde_json::Value, revised: String) -> Self {
        Self {
            response,
            revised: Some(revised),
            review_calls: Arc::new(Mutex::new(0)),
        }
    }
}

#[async_trait]
impl Agent for MockAgent {
    async fn prompt(&self, _input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        Ok(self.response.clone())
    }

    async fn start(&self) {}

    async fn snapshot(&self, _task_id: String) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
        Ok(cog_core::AgentCheckpoint {
            checkpoint_id: String::new(),
            task_id: String::new(),
            agent_state: serde_json::Value::Null,
            context_window: Vec::new(),
            event_offset: 0,
            timestamp: chrono::Utc::now(),
        })
    }

    async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn continue_(&self, _input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        Ok(self.response.clone())
    }

    async fn steer(&self, _instruction: String) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn abort(&self) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn reset(&self) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn state(&self) -> cog_core::SFResult<AgentState> {
        Ok(AgentState::Idle)
    }

    async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn chat_stream(
        &self,
        _messages: &[cog_core::Message],
        _options: &cog_core::ChatOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(1);
        producer.end(cog_core::ChatResponse::default());
        Ok(stream)
    }

    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &cog_core::CompleteOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        self.chat_stream(&[], &cog_core::ChatOptions::default())
            .await
    }

    async fn read_board(&self, _task_id: &str, _field: &str) -> cog_core::SFResult<Option<String>> {
        Ok(None)
    }

    async fn write_board(
        &self,
        _task_id: &str,
        _field: &str,
        _value: &str,
    ) -> cog_core::SFResult<()> {
        Ok(())
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
        let (_tx, rx) = tokio::sync::broadcast::channel(1);
        rx
    }

    async fn receive_message(&self, _msg: InboxMessage) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn review_and_revise(
        &self,
        output: &str,
        _config: &SelfReviewConfig,
    ) -> cog_core::SFResult<(String, SelfReviewResult)> {
        *self.review_calls.lock().unwrap() += 1;
        let text = self.revised.clone().unwrap_or_else(|| output.to_string());
        Ok((
            text,
            SelfReviewResult::Pass {
                score: 0.9,
                summary: "mock review".into(),
            },
        ))
    }
}

// ---------------------------------------------------------------------------
// MockAgentManager / MockLlm / MockKnowledgeBackend
// ---------------------------------------------------------------------------

/// Creates role-based mock agents so a full squad can run end-to-end.
struct MockAgentManager;

#[async_trait]
impl AgentManager for MockAgentManager {
    async fn create_agent(
        &self,
        _agent_id: &str,
        role: &str,
        _llm: Arc<dyn LlmClient>,
        _task_id: Option<&str>,
    ) -> cog_core::SFResult<Arc<dyn Agent>> {
        let response = match role {
            "generator" => serde_json::json!({
                "content": {"code": "fn main() { println!(\"hello\"); }"},
                "artifacts": [],
            }),
            "evaluator" => serde_json::json!({
                "verdict": "pass",
                "score": 92,
                "feedback": "looks good",
                "criteria": [],
                "verdicts": [{"id": "i1", "ok": true, "reason": "结果在产出里，读得通"}],
            }),
            // planner / moderator / anything else
            _ => serde_json::json!({
                "summary": "mock plan",
                "definition": "这份活是给一件小东西写出可读的结果；写出、跑通、说得清就算做完。",
                "items": [{
                    "id": "i1",
                    "terminal": "结果写出来了，并且读得通",
                    "now": "还没有结果",
                    "gap": "把结果写出来",
                }],
                "plan": {"approach": "mock"},
                "sub_tasks": [
                    {"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": [],
                     "acceptance": ["the answer names the file it changed"]}
                ],
            }),
        };
        Ok(Arc::new(MockAgent::new(response)))
    }

    async fn dispatch(&self, _msg: InboxMessage) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn list_workers(&self) -> cog_core::SFResult<Vec<WorkerInfo>> {
        Ok(Vec::new())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn retire_task_agents(&self, _task_id: &str) -> cog_core::SFResult<usize> {
        // 每次调用现造一个替身，没有名册可收。
        Ok(0)
    }

    async fn get_agent(&self, _agent_id: &str) -> cog_core::SFResult<Option<Arc<dyn Agent>>> {
        Ok(None)
    }
}

struct MockLlm;

#[async_trait]
impl LlmClient for MockLlm {
    async fn chat_stream(
        &self,
        _messages: &[cog_core::Message],
        _options: &cog_core::ChatOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        let (stream, mut producer) = cog_core::AssistantMessageEventStream::with_capacity(1);
        producer.end(cog_core::ChatResponse::default());
        Ok(stream)
    }

    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &cog_core::CompleteOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        self.chat_stream(&[], &cog_core::ChatOptions::default())
            .await
    }

    async fn chat(
        &self,
        _messages: &[cog_core::Message],
        _options: &cog_core::ChatOptions,
    ) -> cog_core::SFResult<cog_core::ChatResponse> {
        Ok(cog_core::ChatResponse::default())
    }

    async fn health_check(&self) -> bool {
        true
    }
}

/// Records `archive_execution` calls.
struct MockKnowledgeBackend {
    archived: Mutex<Vec<String>>,
}

impl MockKnowledgeBackend {
    fn new() -> Self {
        Self {
            archived: Mutex::new(Vec::new()),
        }
    }

    fn archived_count(&self) -> usize {
        self.archived.lock().unwrap().len()
    }
}

#[async_trait]
impl KnowledgeBackend for MockKnowledgeBackend {
    async fn retrieve_relevant(
        &self,
        _task: &Task,
        _query: &str,
        _top_k: usize,
    ) -> cog_core::SFResult<Vec<KnowledgeEntry>> {
        Ok(Vec::new())
    }

    async fn retrieve_similar_decompositions(
        &self,
        _goal_class: &str,
        _goal: &str,
        _top_k: usize,
    ) -> cog_core::SFResult<Vec<TaskDecompositionPattern>> {
        Ok(Vec::new())
    }

    async fn retrieve_similar_implementations(
        &self,
        _task_type: &str,
        _input_summary: &str,
        _top_k: usize,
    ) -> cog_core::SFResult<Vec<ImplementationExample>> {
        Ok(Vec::new())
    }

    async fn retrieve_failure_patterns(
        &self,
        _task_type: &str,
        _top_k: usize,
    ) -> cog_core::SFResult<Vec<FailurePattern>> {
        Ok(Vec::new())
    }

    async fn retrieve_task_history(
        &self,
        _task_id: &str,
    ) -> cog_core::SFResult<Vec<TaskExecutionRecord>> {
        Ok(Vec::new())
    }

    async fn archive_execution(&self, task: &Task, result: &TaskResult) -> cog_core::SFResult<()> {
        assert!(result.success, "only successful results should be archived");
        self.archived.lock().unwrap().push(task.id.clone());
        Ok(())
    }

    async fn archive_decomposition(
        &self,
        _task: &Task,
        _sub_task_types: &[String],
    ) -> cog_core::SFResult<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn test_task(goal: &str) -> Task {
    Task::new(
        format!("test-{}", uuid::Uuid::new_v4()),
        cog_core::TaskType::Custom("test".into()),
        serde_json::json!({"goal": goal}),
    )
}

fn self_review_config() -> SelfReviewConfig {
    SelfReviewConfig {
        max_iterations: 1,
        quality_threshold: 0.8,
        revise: true,
        spec: None,
        best_practices: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn generator_applies_self_review_revision() {
    let original = serde_json::json!({
        "content": {"code": "fn main() {}"},
        "artifacts": [],
    });
    let revised = serde_json::json!({
        "content": {"code": "fn main() { println!(\"revised\"); }"},
        "artifacts": [],
    })
    .to_string();

    let agent = MockAgent::with_revision(original, revised);
    let review_calls = agent.review_calls.clone();
    let actor = GeneratorActor::new(Arc::new(agent)).with_self_review(self_review_config());

    let task = test_task("write a simple main function");
    let output = actor
        .generate(
            &task,
            &serde_json::json!({}),
            0,
            cog_collaboration::actors::PreviousAttempt::default(),
            None,
        )
        .await;

    assert_eq!(
        *review_calls.lock().unwrap(),
        1,
        "self-review should run once"
    );
    assert_eq!(
        output.content["code"], "fn main() { println!(\"revised\"); }",
        "generator output should be replaced by the revised text"
    );
}

#[tokio::test]
async fn planner_applies_self_review_revision() {
    let original = serde_json::json!({
        "summary": "original plan",
        "definition": "这一类的定义：一小段可读的结果；写出并跑通算做完。",
        "plan": {},
        "sub_tasks": [],
    });
    let revised = serde_json::json!({
        "summary": "revised plan",
        "definition": "这一类的定义：一小段可读的结果；写出并跑通算做完。",
        "plan": {"approach": "better"},
        "sub_tasks": [
            {"id": "t1", "name": "Revised Task", "task_type": "generate", "input": {}, "blocked_by": []}
        ],
    })
    .to_string();

    let agent = MockAgent::with_revision(original, revised);
    let actor = PlannerActor::new(Arc::new(agent)).with_self_review(self_review_config());

    let task = test_task("plan a simple hello world");
    let output = actor.plan(&task, 0, None, None, None, None).await;

    assert_eq!(output.summary, "revised plan");
    assert_eq!(
        output.sub_tasks.len(),
        1,
        "revised sub_tasks should be parsed"
    );
}

#[tokio::test]
async fn no_self_review_config_skips_review() {
    let agent = MockAgent::with_revision(
        serde_json::json!({"content": {"code": "x"}, "artifacts": []}),
        serde_json::json!({"content": {"code": "y"}, "artifacts": []}).to_string(),
    );
    let review_calls = agent.review_calls.clone();
    // No with_self_review — default behavior must be unchanged.
    let actor = GeneratorActor::new(Arc::new(agent));

    let task = test_task("write a simple main function");
    let output = actor
        .generate(
            &task,
            &serde_json::json!({}),
            0,
            cog_collaboration::actors::PreviousAttempt::default(),
            None,
        )
        .await;

    assert_eq!(
        *review_calls.lock().unwrap(),
        0,
        "review must not run without config"
    );
    assert_eq!(output.content["code"], "x");
}

/// A self-evolution round's moderator output is a JSON value the roundtable
/// parses before any review would run, so a revision can only rewrite prose the
/// parser already accepted — the same reason the plan and the change artifact
/// are not reviewed on this path. The moderator was the last stage on it still
/// paying for the review, and it is the slowest cell in the ledger.
///
/// The control is in the same test on purpose: the skip is a property of the
/// task, not of the moderator, so an ordinary task must still buy the review.
#[tokio::test]
async fn a_self_evolution_moderator_output_is_not_self_reviewed() {
    let reply = serde_json::json!({"decision": "continue", "reasoning": "another round"});

    let self_evo_agent = MockAgent::new(reply.clone());
    let self_evo_calls = self_evo_agent.review_calls.clone();
    let moderator =
        ModeratorActor::new(Arc::new(self_evo_agent)).with_self_review(self_review_config());
    let self_evo_task = Task::new(
        format!("test-{}", uuid::Uuid::new_v4()),
        cog_core::TaskType::Custom("self_evolution".into()),
        serde_json::json!({"goal": "rework the parser"}),
    );
    moderator
        .moderate(&self_evo_task, &[], &serde_json::json!({}), 0.8)
        .await;

    assert_eq!(
        *self_evo_calls.lock().unwrap(),
        0,
        "a parsed decision is not reviewed: the review rewrites prose only, and \
         the roundtable has already taken the decision out of this output"
    );

    let plain_agent = MockAgent::new(reply);
    let plain_calls = plain_agent.review_calls.clone();
    let moderator =
        ModeratorActor::new(Arc::new(plain_agent)).with_self_review(self_review_config());
    moderator
        .moderate(
            &test_task("tidy the widget"),
            &[],
            &serde_json::json!({}),
            0.8,
        )
        .await;

    assert_eq!(
        *plain_calls.lock().unwrap(),
        1,
        "the skip is about the task being a self-evolution one, not about the \
         moderator: an ordinary round still reviews the decision"
    );
}

/// A reply whose own payload names a deterministic cause is not the generator's
/// answer: it is a spent iteration budget, which the pipeline already reads as
/// terminal and stops on. Reviewing it would grade a placeholder, so the review
/// is skipped — while the cause stays on the output, because the skip must not
/// swallow the reason the pipeline stops for.
///
/// The control is the same actor on an ordinary reply, so the count reads as
/// "this output is not reviewable" rather than "the generator never reviews".
#[tokio::test]
async fn a_generator_output_naming_a_deterministic_cause_is_not_self_reviewed() {
    let spent_budget = serde_json::json!({
        "status": "max_iterations_reached",
        "iterations": 10,
        "pending_tool_calls": 3,
    });

    let budget_agent = MockAgent::new(spent_budget);
    let budget_calls = budget_agent.review_calls.clone();
    let actor = GeneratorActor::new(Arc::new(budget_agent)).with_self_review(self_review_config());
    let output = actor
        .generate(
            &test_task("write a simple main function"),
            &serde_json::json!({}),
            0,
            cog_collaboration::actors::PreviousAttempt::default(),
            None,
        )
        .await;

    assert_eq!(
        *budget_calls.lock().unwrap(),
        0,
        "a spent budget is not a change to review"
    );
    assert!(
        output.is_terminal_env_failure(),
        "the skip must not take the cause away: this is what stops the pipeline"
    );

    let plain_agent = MockAgent::new(serde_json::json!({
        "content": {"code": "fn main() {}"},
        "artifacts": [],
    }));
    let plain_calls = plain_agent.review_calls.clone();
    let actor = GeneratorActor::new(Arc::new(plain_agent)).with_self_review(self_review_config());
    actor
        .generate(
            &test_task("write a simple main function"),
            &serde_json::json!({}),
            0,
            cog_collaboration::actors::PreviousAttempt::default(),
            None,
        )
        .await;

    assert_eq!(
        *plain_calls.lock().unwrap(),
        1,
        "an answer that names no cause is still reviewed"
    );
}

/// The evaluator's twin: a judge that spent its own budget hands back an
/// envelope with no verdict in it. The roundtable stops on that reason, so a
/// self-review here would be asking for a critique of a judgement the evaluator
/// never made.
#[tokio::test]
async fn an_evaluator_that_spent_its_budget_is_not_self_reviewed() {
    let budget_agent = MockAgent::new(serde_json::json!({
        "status": "max_iterations_reached",
        "iterations": 10,
        "pending_tool_calls": 3,
    }));
    let budget_calls = budget_agent.review_calls.clone();
    let actor = EvaluatorActor::new(Arc::new(budget_agent)).with_self_review(self_review_config());
    let judgement = actor
        .evaluate(
            &test_task("judge the widget"),
            &serde_json::json!({}),
            &serde_json::json!({"content": {"code": "x"}, "artifacts": []}),
            &[],
            &[],
            None,
        )
        .await;

    assert_eq!(
        *budget_calls.lock().unwrap(),
        0,
        "a spent budget is not a judgement to review"
    );
    assert!(
        judgement.is_terminal_env_failure(),
        "the cause has to survive the skip: the roundtable reads it to stop"
    );

    let plain_agent = MockAgent::new(serde_json::json!({
        "verdict": "pass",
        "score": 92,
        "feedback": "looks good",
        "criteria": [],
    }));
    let plain_calls = plain_agent.review_calls.clone();
    let actor = EvaluatorActor::new(Arc::new(plain_agent)).with_self_review(self_review_config());
    actor
        .evaluate(
            &test_task("judge the widget"),
            &serde_json::json!({}),
            &serde_json::json!({"content": {"code": "x"}, "artifacts": []}),
            &[],
            &[],
            None,
        )
        .await;

    assert_eq!(
        *plain_calls.lock().unwrap(),
        1,
        "a real verdict is still reviewed"
    );
}

/// The decomposition loop reads the plan it just parsed against its own
/// structural gate and hands that refusal to the next round, so a self-review
/// here would be a second judge over the same bytes — and its rewritten text
/// would be re-judged by the same gate anyway.
///
/// The control is the same actor and the same reply on the plain `plan` entry
/// point: the skip belongs to the caller that already holds a verdict, not to
/// the planner never being reviewed.
#[tokio::test]
async fn a_plan_the_caller_judges_downstream_is_not_self_reviewed() {
    let reply = serde_json::json!({
        "summary": "mock plan",
        "plan": {"approach": "mock"},
        "sub_tasks": [
            {"id": "t1", "name": "Task 1", "task_type": "generate", "input": {}, "blocked_by": [],
             "acceptance": ["the answer names the file it changed"]}
        ],
    });

    let judged_agent = MockAgent::new(reply.clone());
    let judged_calls = judged_agent.review_calls.clone();
    let planner = PlannerActor::new(Arc::new(judged_agent)).with_self_review(self_review_config());
    let output = planner
        .plan_judged_downstream(&test_task("plan the widget"), 0, None, None, None, None)
        .await;

    assert_eq!(
        *judged_calls.lock().unwrap(),
        0,
        "a plan the caller judges by program is not worth a second judge"
    );
    assert_eq!(
        output.summary, "mock plan",
        "the skip must not swallow or rewrite the plan the caller is about to judge"
    );

    let reviewed_agent = MockAgent::new(reply);
    let reviewed_calls = reviewed_agent.review_calls.clone();
    let planner =
        PlannerActor::new(Arc::new(reviewed_agent)).with_self_review(self_review_config());
    let output = planner
        .plan(&test_task("plan the widget"), 0, None, None, None, None)
        .await;

    assert_eq!(
        *reviewed_calls.lock().unwrap(),
        1,
        "the skip is about the caller already holding a verdict, not about the planner"
    );
    assert_eq!(output.summary, "mock plan");
}

#[tokio::test]
async fn collaboration_executor_archives_successful_execution() {
    let knowledge = Arc::new(MockKnowledgeBackend::new());
    let executor = CollaborationExecutor::new()
        .with_llm_provider(Arc::new(MockLlm))
        .with_agent_manager(Arc::new(MockAgentManager))
        .with_knowledge_backend(knowledge.clone());

    let mut task = test_task("implement a simple hello world function");
    task.is_executable = false;

    let result = cog_core::TaskExecutor::execute(&executor, &task)
        .await
        .expect("decomposition should succeed with stub agents");
    assert!(result.success);

    // archive_execution runs in a spawned background task — poll briefly.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while knowledge.archived_count() == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "archive_execution was not called"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let archived = knowledge.archived.lock().unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0], task.id);
}
