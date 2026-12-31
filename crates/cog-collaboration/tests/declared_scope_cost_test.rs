//! What a request that declares its own scope costs, and what it still goes
//! through.
//!
//! The routing rule still labels the size a request declares, and every run
//! goes through the single PGE graph. These tests run both ends of the declared
//! scale through the real squad executor — the same one the main flow drives —
//! and count the calls each costs: a declared scope gets one plan, one producing
//! call, and the same gates, not a planner-free shortcut.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use cog_collaboration::{PgeMode, SquadConfig, SquadExecutor};
use cog_core::{
    Agent, AgentManager, InboxMessage, LlmClient, SelfReviewConfig, Task, TaskType, WorkerInfo,
};

// ---------------------------------------------------------------------------
// Call log — one stub answering every role, counted per role
// ---------------------------------------------------------------------------

/// Every prompt a stub was asked for, by role.
///
/// A total alone would not show which stage is missing: the shortcut's whole
/// claim is that one *role* is never asked, and a count that cannot see roles
/// cannot tell that apart from a run that asked everyone cheaper.
#[derive(Default)]
struct CallLog {
    by_role: Mutex<HashMap<String, usize>>,
}

impl CallLog {
    fn record(&self, role: &str) {
        *self
            .by_role
            .lock()
            .unwrap()
            .entry(role.to_string())
            .or_default() += 1;
    }

    fn total(&self) -> usize {
        self.by_role.lock().unwrap().values().sum()
    }

    fn role(&self, role: &str) -> usize {
        self.by_role
            .lock()
            .unwrap()
            .get(role)
            .copied()
            .unwrap_or_default()
    }
}

/// A structurally sound one-line diff: the same artifact comes out of both
/// topologies, so the change-artifact gate both of them run is judged on
/// identical input.
const CHANGE_DIFF: &str = "--- a/docs/quickstart.md\n\
                            +++ b/docs/quickstart.md\n\
                            @@ -1 +1 @@\n\
                            -Install the agent.\n\
                            +Install the agent and start it.\n";

/// The same change as the checkout reports it: `git diff` writes the
/// `diff --git` line first, and a read that does not carry it is not read as
/// the tree's answer at all.
const WORKSPACE_DIFF: &str = "diff --git a/docs/quickstart.md b/docs/quickstart.md\n\
                              index 1111111..2222222 100644\n\
                              --- a/docs/quickstart.md\n\
                              +++ b/docs/quickstart.md\n\
                              @@ -1 +1 @@\n\
                              -Install the agent.\n\
                              +Install the agent and start it.\n";

/// What the checkout behind a round reads back as.
///
/// A producing round is asked about its tree, and the three answers are three
/// different situations: a round that wrote its change, a round that left the
/// tree alone, and a run with no tree to read. They cost differently, so the
/// double says which one it is instead of leaving the default.
#[derive(Clone)]
enum Checkout {
    Changed(String),
    Untouched,
    Unreadable,
}

struct StubAgent {
    role: String,
    response: serde_json::Value,
    log: Arc<CallLog>,
    checkout: Checkout,
}

#[async_trait]
impl Agent for StubAgent {
    async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        self.log.record(&self.role);
        if self.role == "planner" {
            if let Some(items) = input
                .pointer("/context/fixed_batch/items")
                .and_then(|value| value.as_array())
                .filter(|items| !items.is_empty())
            {
                let mut response = self.response.clone();
                response["items"] = serde_json::Value::Array(
                    items
                        .iter()
                        .filter_map(|item| item.get("id").and_then(|id| id.as_str()))
                        .map(|id| {
                            serde_json::json!({
                                "id": id,
                                "terminal": "请求点名的文字已经改成要求的样子",
                                "now": "工作区仍是旧文案",
                                "gap": "把文字改成请求要求的样子",
                            })
                        })
                        .collect(),
                );
                return Ok(response);
            }
        }
        // 完成判读按待办逐条判，待办的序号在请求里：替身照着问到的序号逐条答 OK，
        // 而不是背一份写死的序号——声明式范围那条路只有一条待办，序号由平台给，
        // 背死的替身会在那一条上答「什么都没说」。
        if self.role == "evaluator" {
            if let Some(items) = input.get("items").and_then(|v| v.as_array()) {
                let verdicts: Vec<serde_json::Value> = items
                    .iter()
                    .filter_map(|item| item.get("id").and_then(|id| id.as_str()))
                    .map(|id| {
                        serde_json::json!({
                            "id": id,
                            "ok": true,
                            "reason": "读了请求点名的那一处，改动与请求一致",
                        })
                    })
                    .collect();
                if !verdicts.is_empty() {
                    let mut response = self.response.clone();
                    response["verdicts"] = serde_json::Value::Array(verdicts);
                    return Ok(response);
                }
            }
        }
        Ok(self.response.clone())
    }

    /// The diff the round left in its checkout, as the real agent harvests it
    /// with `git diff`.
    async fn workspace_change(
        &self,
        _task_id: &str,
        _exclude: &[String],
    ) -> cog_core::SFResult<Option<String>> {
        match &self.checkout {
            Checkout::Changed(diff) => Ok(Some(diff.clone())),
            Checkout::Untouched => Ok(None),
            Checkout::Unreadable => Err(cog_core::SFError::Internal(
                "this run has no checkout to read".into(),
            )),
        }
    }

    async fn start(&self) {}

    async fn continue_(&self, _input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        Ok(serde_json::Value::Null)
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

    async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
        Ok(cog_core::AgentState::Idle)
    }

    async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
        Ok(())
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
        let (_tx, rx) = tokio::sync::broadcast::channel(1);
        rx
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

    async fn receive_message(&self, _msg: InboxMessage) -> cog_core::SFResult<()> {
        Ok(())
    }

    /// The self-review loop is itself calls to the same upstream, so a review
    /// counts like any other prompt — leaving it out would understate what a
    /// topology costs and hide what dropping a stage actually buys.
    async fn review_and_revise(
        &self,
        output: &str,
        _config: &SelfReviewConfig,
    ) -> cog_core::SFResult<(String, cog_core::SelfReviewResult)> {
        self.log.record(&format!("{}:review", self.role));
        Ok((
            output.to_string(),
            cog_core::SelfReviewResult::Pass {
                score: 0.9,
                summary: "stub review".into(),
            },
        ))
    }
}

/// 一个座位被建起来时交出去的那份声明，按交出去的原文记。
///
/// 记的是 `create_agent_declaring` 收到的参数，不是 squad 配置里的字段：中间任何
/// 一层把它丢掉，配置里仍然写着，而判活的尺子上没有。
#[derive(Debug, Clone)]
struct Seat {
    agent_id: String,
    role: String,
    directions: Vec<String>,
}

struct StubAgentManager {
    log: Arc<CallLog>,
    checkout: Checkout,
    seats: Arc<Mutex<Vec<Seat>>>,
}

#[async_trait]
impl AgentManager for StubAgentManager {
    async fn create_agent(
        &self,
        _agent_id: &str,
        role: &str,
        _llm: Arc<dyn LlmClient>,
        _task_id: Option<&str>,
    ) -> cog_core::SFResult<Arc<dyn Agent>> {
        let response = match role {
            "generator" => serde_json::json!({
                "content": CHANGE_DIFF,
            }),
            // A pass that judged no declared criterion is downgraded to a fail,
            // and the repair loop then buys another generation -- so the call
            // count this file measures would be counting the stub's laziness
            // rather than the topology. A real evaluator answers the criteria it
            // was given; the double has to do the same.
            "evaluator" => serde_json::json!({
                "verdict": "pass",
                "score": 92,
                "feedback": "the diff applies and matches the request",
                "criteria": [{
                    "name": "the wording is fixed",
                    "score": 90,
                    "comment": "the diff rewords the installation step",
                }],
                // 完成判读按待办逐条判：判者对每一条终态答 ok 与否、读了什么。
                // 只答 criteria 的那一版在 `verdicts` 上读到空，整跑收成「判者没答」。
                "verdicts": [{
                    "id": "i1",
                    "ok": true,
                    "reason": "读了 docs/quickstart.md 的安装那一段，措辞已按要求改过",
                }],
            }),
            // The moderator keeps the debate going; the second consecutive pass
            // is what ends it, so the round count does not depend on the stub.
            "moderator" => serde_json::json!({
                "decision": "continue",
                "reasoning": "another round",
            }),
            // 内置计划契约点名 `definition`（这一类活是什么、怎样算做完）。
            _ => serde_json::json!({
                "summary": "plan",
                "definition": "这份活是把请求点名的那处文字改成它要求的样子；改动落地、对得上请求就算做完。",
                "plan": { "approach": "直接改" },
                // 完成判读按待办三格判：终态是一句自然语言，现在是从树上读来的，
                // 差距是两者之差。没有这三格，判者没有可判的东西。
                "items": [{
                    "id": "i1",
                    "terminal": "请求点名的那处文字已经改成它要求的样子",
                    "now": "文字还是原来的说法",
                    "gap": "把文字改成请求要求的样子",
                }],
                "sub_tasks": [],
            }),
        };
        Ok(Arc::new(StubAgent {
            role: role.to_string(),
            response,
            log: Arc::clone(&self.log),
            checkout: self.checkout.clone(),
        }))
    }

    async fn create_agent_declaring(
        &self,
        agent_id: &str,
        role: &str,
        llm: Arc<dyn LlmClient>,
        task_id: Option<&str>,
        stated_directions: Vec<String>,
    ) -> cog_core::SFResult<Arc<dyn Agent>> {
        self.seats.lock().unwrap().push(Seat {
            agent_id: agent_id.to_string(),
            role: role.to_string(),
            directions: stated_directions,
        });
        self.create_agent(agent_id, role, llm, task_id).await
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

struct StubLlm;

#[derive(Default)]
struct TestRoundEvents {
    open: Mutex<Vec<cog_core::RoundOpened>>,
}

#[async_trait]
impl cog_core::RoundEvents for TestRoundEvents {
    fn writer(&self) -> &str {
        "declared-scope-cost-test"
    }

    async fn open(&self, round: &cog_core::RoundOpened) -> cog_core::SFResult<()> {
        let mut open = self.open.lock().unwrap();
        if open.iter().any(|item| item.round == round.round) {
            return Ok(());
        }
        open.push(round.clone());
        Ok(())
    }

    async fn open_rounds(&self) -> cog_core::SFResult<Vec<cog_core::RoundOpened>> {
        Ok(self.open.lock().unwrap().clone())
    }

    async fn close(&self, round: &str, _actor: &str) -> cog_core::SFResult<()> {
        let mut open = self.open.lock().unwrap();
        open.retain(|item| item.round != round);
        Ok(())
    }
}

#[async_trait]
impl LlmClient for StubLlm {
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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A task of the kind the change pipeline consumes, so a run is judged by the
/// change-artifact gate rather than by a rubric it never reaches.
fn self_evolution_task(goal: &str) -> Task {
    pending_task(
        goal,
        format!("task-{}", uuid::Uuid::new_v4()),
        TaskType::Custom("self_evolution".into()),
        serde_json::json!({
            "goal": goal,
            "evolution_mode": "generate_change",
            "touches": ["docs/quickstart.md"],
            "observable_surfaces": [{
                "kind": "change",
                "selector": "docs/quickstart.md",
                "adapter": "git_diff"
            }]
        }),
    )
}

/// The same task before any planner call has filled its three cells. A PGE
/// task in this state must be planned exactly once before its batch is pinned.
fn unplanned_self_evolution_task(goal: &str) -> Task {
    let mut task = self_evolution_task(goal);
    task.terminal.clear();
    task.now.clear();
    task.gap.clear();
    task
}

/// A task with no change artifact to validate, which leaves the evaluator as
/// the LLM judge it is everywhere else.
fn plain_task(goal: &str) -> Task {
    pending_task(
        goal,
        format!("task-{}", uuid::Uuid::new_v4()),
        TaskType::Custom("test".into()),
        serde_json::json!({
            "goal": goal,
            "touches": ["docs/quickstart.md"],
        }),
    )
}

fn pending_task(goal: &str, id: String, task_type: TaskType, input: serde_json::Value) -> Task {
    let mut task = Task::new(id, task_type, input);
    task.terminal = format!("the requested change is in place: {goal}");
    task.now = "the workspace still has the old wording".into();
    task.gap = format!("apply the requested change: {goal}");
    task
}

fn squad_config(goal: &str, task: &Task, pge_mode: PgeMode) -> SquadConfig {
    SquadConfig {
        goal: goal.to_string(),
        context: task.input.clone(),
        pge_mode,
        // No strategy escalation: this test is about the two topologies the
        // routing picked, and a run that escalated would be a third one.
        is_self_evolution: task.is_self_evolution(),
        stated_directions: task.stated_directions(),
        ..Default::default()
    }
}

/// Run one task under the topology its own declaration earns, and report the
/// calls it cost.
///
/// The checkout a producing round reads back is the round's own: a round that
/// did its job wrote the change, and this is the case every topology pays for
/// the same way.
async fn run_declared(task: Task) -> (bool, Arc<CallLog>) {
    run_declared_over(Checkout::Changed(WORKSPACE_DIFF.to_string()), task).await
}

/// The same run, with the checkout stated instead of assumed.
async fn run_declared_over(checkout: Checkout, task: Task) -> (bool, Arc<CallLog>) {
    let (success, log, _) = run_declared_recording(checkout, task).await;
    (success, log)
}

/// The same run, reporting the seats it created and the declaration each got.
async fn run_declared_recording(
    checkout: Checkout,
    task: Task,
) -> (bool, Arc<CallLog>, Arc<Mutex<Vec<Seat>>>) {
    run_declared_recording_with_self_review(checkout, task, None).await
}

async fn run_declared_recording_with_self_review(
    checkout: Checkout,
    task: Task,
    self_review: Option<SelfReviewConfig>,
) -> (bool, Arc<CallLog>, Arc<Mutex<Vec<Seat>>>) {
    let goal = task
        .input
        .get("goal")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let mode = PgeMode::Pipeline;
    let log = Arc::new(CallLog::default());
    let seats: Arc<Mutex<Vec<Seat>>> = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(cog_test_support::MemoryStateBackend::new());
    cog_core::StateBackend::dag_set_task(backend.as_ref(), "default", &task.id, &task)
        .await
        .expect("the test task can be recorded as task fact");
    let mut executor = SquadExecutor::new()
        .with_llm_provider(Arc::new(StubLlm))
        .with_agent_manager(Arc::new(StubAgentManager {
            log: Arc::clone(&log),
            checkout,
            seats: Arc::clone(&seats),
        }))
        .with_state_backend(backend)
        .with_round_events(Arc::new(TestRoundEvents::default()))
        .with_workspace_id("default");
    if let Some(config) = self_review {
        executor = executor.with_self_review(config);
    }

    let result = executor
        .execute_squad(task.id.clone(), squad_config(&goal, &task, mode))
        .await;

    assert_eq!(
        result.pge_mode, mode,
        "the run must use the routed topology"
    );
    // 失败时把执行器自己说的原因带出来：这一族判的是「改到没改到」，而一句
    // 「没落地」不告诉读的人卡在哪一步（计划被拒、判读没答、产物不合门）。
    if !result.success {
        println!(
            "run failed: error={:?} cause={:?} result={:?}",
            result.error, result.cause, result.result
        );
    }
    (result.success, log, seats)
}

/// 有人就这件活说过方向，每个座位都带着它去判自己的产出。
///
/// 方向此前只变成一件新活：判这份活的尺子上没有它，「按我说过的算好」与「按默认
/// 算好」在读数上同形。这条测试走真实的派单路径，看的是建每个座位时真正交出去的
/// 那份声明——配置里写着而中间某一层丢掉，正是这条测试要红的那一格。
#[tokio::test]
async fn a_direction_stated_about_the_work_reaches_every_seat_that_judges_it() {
    let mut task = self_evolution_task("quote the failing line in the review");
    task.input[cog_core::INPUT_SIGNAL] = serde_json::json!({
        "kind": cog_core::TASTE_SIGNAL_KIND,
        "taste_kind": "direction_preference",
        "payload": {
            "kind": "direction_preference",
            "preferred": "quoting the failing line",
            "alternative": "a prose verdict",
            "rationale": "prose verdicts could not be checked"
        }
    });

    let (_, _, seats) =
        run_declared_recording(Checkout::Changed(WORKSPACE_DIFF.to_string()), task).await;
    let seats = seats.lock().unwrap().clone();
    assert!(
        !seats.is_empty(),
        "这次运行一个座位都没建：这条判据什么都没在守"
    );
    for seat in &seats {
        assert_eq!(
            seat.directions.len(),
            1,
            "建 {} 时把方向丢了：它判自己的产出时按的是没人说过的那一份标准",
            seat.role
        );
        assert!(
            seat.agent_id.starts_with("squad:") && seat.agent_id.ends_with(&seat.role),
            "{} 座位应使用自己的 agent id 作为执行身份，实际是 {}",
            seat.role,
            seat.agent_id
        );
        assert!(
            seat.directions[0].contains("quoting the failing line"),
            "{} 拿到的是概括过的一句，不是提交者的原话：{:?}",
            seat.role,
            seat.directions
        );
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// A prose-only edit whose file the request names already carries all three
/// closed cells, so it skips replanning and runs on the single PGE graph.
/// One producing call follows, judged by the same change-artifact gate every
/// self-evolution run is judged by.
#[tokio::test]
async fn an_already_planned_prose_scope_skips_replanning_in_the_single_pge_graph() {
    let (success, log) = run_declared(self_evolution_task(
        "fix the wording in `docs/quickstart.md`",
    ))
    .await;

    assert!(
        success,
        "the declared scope still has to produce a passing artifact"
    );
    assert_eq!(
        log.role("planner"),
        0,
        "already closed cells must not buy another planner call: {:?}",
        log.by_role.lock().unwrap()
    );
    assert_eq!(
        log.role("generator"),
        1,
        "one producing call, and no retry bought anything: {:?}",
        log.by_role.lock().unwrap()
    );
}

/// A run with no checkout to read is not asked a second time.
///
/// The re-ask exists for a round whose tree came back untouched: the round can
/// write the change into that tree instead of describing it. When the tree
/// could not be read at all there is nothing for the second answer to write
/// into, and the two situations produce the same artifact source — a diff that
/// came from the model — so a rule keyed on the source alone buys a generation
/// that cannot change anything.
#[tokio::test]
async fn a_run_with_no_readable_checkout_is_not_asked_twice() {
    let (_success, log) = run_declared_over(
        Checkout::Unreadable,
        self_evolution_task("fix the wording in `docs/quickstart.md`"),
    )
    .await;

    assert_eq!(
        log.role("generator"),
        1,
        "there is no tree to write into, so a second ask cannot change the answer: {:?}",
        log.by_role.lock().unwrap()
    );
}

/// A round whose tree came back untouched is asked again, once.
///
/// This is the case the re-ask was written for: the tree was read and it is
/// there, so the second answer has somewhere to write the change the first one
/// only described. It is also the half that keeps the rule from being read as
/// "never ask twice" -- the cost the previous test measures is the same round
/// answering a question that had no answer to give.
#[tokio::test]
async fn a_round_that_left_its_checkout_untouched_is_asked_again() {
    let (_success, log) = run_declared_over(
        Checkout::Untouched,
        self_evolution_task("fix the wording in `docs/quickstart.md`"),
    )
    .await;

    assert_eq!(
        log.role("generator"),
        2,
        "the tree was read and had nothing in it, so the round gets one more \
         chance to write: {:?}",
        log.by_role.lock().unwrap()
    );
}

/// A declared scope with closed cells skips the planner but still runs the
/// generator and the independent evaluator on the single PGE graph.
#[tokio::test]
async fn a_declared_scope_with_cells_skips_replanning_and_still_judges() {
    let (success, log) = run_declared(plain_task("fix the wording in `docs/quickstart.md`")).await;

    assert!(success);
    assert_eq!(
        log.role("planner"),
        0,
        "already closed cells must not buy another planner call: {:?}",
        log.by_role.lock().unwrap()
    );
    assert!(
        log.role("generator") > 0 && log.role("evaluator") > 0,
        "a generator and an evaluator that did not write the artifact: {:?}",
        log.by_role.lock().unwrap()
    );
}

/// Both ends of the declared scale run on the same single PGE graph and pass
/// the same gates. The two tasks differ only in what they declare — same stub,
/// same self-review config, same artifact — so equal call counts show that the
/// declared size no longer buys a different topology.
#[tokio::test]
async fn a_text_only_change_runs_the_same_single_pge_graph_as_a_module_level_one() {
    let (prose_passed, prose) = run_declared(self_evolution_task(
        "fix the wording in `docs/quickstart.md`",
    ))
    .await;
    let (module_passed, module) = run_declared(self_evolution_task(
        "rework the parser across crates/cog-parser/src/lib.rs, \
         crates/cog-parser/src/lexer.rs, crates/cog-parser/src/ast.rs, \
         crates/cog-parser/src/error.rs",
    ))
    .await;

    assert!(prose_passed, "the text-only change must land");
    assert!(module_passed, "the module-level change must land");

    let (prose_calls, module_calls) = (prose.total(), module.total());
    println!(
        "calls: prose-only {prose_calls} {:?}, module-level {module_calls} {:?}",
        prose.by_role.lock().unwrap(),
        module.by_role.lock().unwrap()
    );
    assert_eq!(
        prose_calls,
        module_calls,
        "both declared scales run the same single PGE graph: \
         {prose_calls} vs {module_calls} ({:?} vs {:?})",
        prose.by_role.lock().unwrap(),
        module.by_role.lock().unwrap()
    );
    assert_eq!(
        prose.role("planner"),
        0,
        "the text-only change already has cells and is not replanned: {:?}",
        prose.by_role.lock().unwrap()
    );
    assert_eq!(
        module.role("planner"),
        0,
        "the module-level change already has cells and is not replanned: {:?}",
        module.by_role.lock().unwrap()
    );
}

/// Open PGE work without its three cells is planned once before the batch is
/// pinned; the planner's answer becomes the task facts the execution reads.
#[tokio::test]
async fn an_open_scope_is_planned_once_before_the_single_pge_graph_executes() {
    let (passed, log) = run_declared(unplanned_self_evolution_task(
        "fix the wording in `docs/quickstart.md`",
    ))
    .await;

    assert!(passed, "the planned task must execute to its terminal");
    assert_eq!(
        log.role("planner"),
        1,
        "open PGE work is planned exactly once: {:?}",
        log.by_role.lock().unwrap()
    );
    assert_eq!(
        log.role("generator"),
        1,
        "the pinned cells drive one producing call: {:?}",
        log.by_role.lock().unwrap()
    );
    assert_eq!(
        log.role("evaluator"),
        1,
        "the planned cells are independently judged: {:?}",
        log.by_role.lock().unwrap()
    );
}

/// A self-evolution plan is not handed to self-review, for the same reason the
/// change artifact is not: the plan is a JSON value the pipeline parses before
/// the review would run, so a revision can only rewrite prose. The plan is the
/// largest thing either actor hands over, and the review of a document that
/// size is the slowest cell in the ledger — it runs to its timeout when the
/// model answers in prose, which is exactly the answer this path rules out.
#[tokio::test]
async fn a_self_evolution_plan_is_not_self_reviewed() {
    let (passed, log, _) = run_declared_recording_with_self_review(
        Checkout::Changed(WORKSPACE_DIFF.to_string()),
        unplanned_self_evolution_task(
            "rework the parser across crates/cog-parser/src/lib.rs, \
             crates/cog-parser/src/lexer.rs, crates/cog-parser/src/ast.rs, \
             crates/cog-parser/src/error.rs",
        ),
        Some(SelfReviewConfig {
            quality_threshold: 0.8,
            revise: true,
            spec: None,
            best_practices: Vec::new(),
        }),
    )
    .await;

    assert!(passed, "the change still has to land");
    assert!(
        log.role("planner") == 1,
        "this open goal is planned once, so what is skipped is the review and not the plan: {:?}",
        log.by_role.lock().unwrap()
    );
    assert_eq!(
        log.role("planner:review"),
        0,
        "a parsed plan is not reviewed: the review rewrites prose only, and the \
         document it would rewrite is the largest one on the path"
    );
}

/// 自检开关是消融实验的对照：同一份任务，不开时一个评审调用都不买，
/// 打开后 generator／evaluator 的输出都走同一处 SelfReviewLoop。
#[tokio::test]
async fn the_self_review_switch_decides_whether_reviews_are_bought() {
    let (off_passed, off_log) =
        run_declared(plain_task("fix the wording in `docs/quickstart.md`")).await;
    assert!(off_passed, "关闭自检时任务照常完成");
    assert_eq!(
        off_log.role("planner:review")
            + off_log.role("generator:review")
            + off_log.role("evaluator:review"),
        0,
        "开关关闭时不得买任何自检调用: {:?}",
        off_log.by_role.lock().unwrap()
    );

    let (on_passed, on_log, _) = run_declared_recording_with_self_review(
        Checkout::Changed(WORKSPACE_DIFF.to_string()),
        plain_task("fix the wording in `docs/quickstart.md`"),
        Some(SelfReviewConfig {
            quality_threshold: 0.8,
            revise: false,
            spec: None,
            best_practices: Vec::new(),
        }),
    )
    .await;
    assert!(on_passed, "打开自检时任务照常完成");
    // Planner's plan is settled by the program gate in this path (counted as
    // `program_judged`, no model call); the generator and evaluator outputs go
    // through the one self-review funnel.
    for role in ["generator", "evaluator"] {
        assert!(
            on_log.role(&format!("{role}:review")) > 0,
            "{role} 的输出应当经统一自检漏斗审查: {:?}",
            on_log.by_role.lock().unwrap()
        );
    }
}
