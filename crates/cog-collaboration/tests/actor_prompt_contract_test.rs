//! The prompt split, read from outside the crate.
//!
//! Every actor hands the runtime a document whose stable half — its
//! instructions, its answer contract — must arrive under the key the agent
//! runtime reads. That is an agreement between two crates, so it is pinned here
//! through the public API rather than from inside the module that writes it.
//!
//! These two guards live in their own process on purpose: the observability
//! plane is one per process, several unit tests in this crate read a cell of it
//! by the difference across their own call, and an actor driven without a
//! self-review configuration counts a skipped review into exactly those cells.
//! In the same binary these guards would perturb readings they are not about.

use std::sync::{Arc, Mutex};

use cog_collaboration::actors::{EvaluatorActor, GeneratorActor, PlannerActor, PreviousAttempt};

/// An agent that keeps every input document it was handed, so a test can read
/// what the actors actually send instead of what they were meant to send.
struct Recorder {
    seen: Mutex<Vec<serde_json::Value>>,
    reply: serde_json::Value,
}

impl Recorder {
    fn new(reply: serde_json::Value) -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
            reply,
        })
    }

    fn inputs(&self) -> Vec<serde_json::Value> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[async_trait::async_trait]
impl cog_core::Agent for Recorder {
    async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(input);
        Ok(self.reply.clone())
    }
    async fn start(&self) {}
    async fn snapshot(&self, _task_id: String) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
        Err(cog_core::SFError::NotImplemented("snapshot".into()))
    }
    async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
        Ok(())
    }
    async fn continue_(&self, _input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        Err(cog_core::SFError::NotImplemented("continue_".into()))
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
    async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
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
        Err(cog_core::SFError::NotImplemented("chat_stream".into()))
    }
    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &cog_core::CompleteOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        Err(cog_core::SFError::NotImplemented("complete_stream".into()))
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
    async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
        Ok(())
    }
}

fn gate_task() -> cog_core::Task {
    cog_core::Task::new(
        "t-prefix",
        cog_core::TaskType::Custom("test".into()),
        serde_json::json!({"goal": "g"}),
    )
}

/// The task a refused change comes back as: the same shape the hand-off builds,
/// with the gate's file list in the payload.
fn rework_task() -> cog_core::Task {
    cog_core::Task::new(
        "rework-change-1",
        cog_core::TaskType::Custom("change_rework".into()),
        serde_json::json!({
            "goal": "Fix a defect the LintIntroduced check reported",
            "evolution_mode": "generate_change",
            "task_kind": "change_rework",
            "failure_digest": "clippy::unnecessary_map_or at crates/bootstrap/src/main.rs:411",
            "named_files": ["crates/bootstrap/src/main.rs"],
        }),
    )
}

/// The two evaluator review roles and the fill-readings fallback are model
/// calls too: their fixed instructions must ride the same stable contract key,
/// not sit in the varying half ahead of this task's goal and items.
#[tokio::test]
async fn review_completion_and_fill_readings_carry_a_stable_contract() {
    use cog_core::contract::task_cells::{LedgerState, TaskCells};

    let item = |id: &str, now: &str| TaskCells {
        id: id.into(),
        terminal: "the world holds it".into(),
        now: now.into(),
        gap: "missing".into(),
        state: LedgerState::Open,
    };

    let evaluator_agent = Recorder::new(serde_json::json!({"verdicts": []}));
    let evaluator = EvaluatorActor::new(evaluator_agent.clone());
    evaluator
        .review_criteria_with_docs("goal a", &[item("i1", "old")], Some("def a"), &[])
        .await;
    evaluator
        .review_criteria_with_docs("goal b", &[item("i2", "new")], None, &[])
        .await;
    let inputs = evaluator_agent.inputs();
    assert_eq!(inputs.len(), 2, "criterion review makes one call per ask");
    let first = cog_core::contract::prompt::split_contract(inputs[0].clone());
    let second = cog_core::contract::prompt::split_contract(inputs[1].clone());
    let contract = first
        .0
        .as_deref()
        .expect("criterion review sends a stable contract");
    assert!(contract.contains("Judge against this run's working tree"));
    assert_eq!(first.0, second.0, "the review contract moved between tasks");
    assert!(first.1.get("contract").is_none());
    assert_eq!(first.1["goal"], "goal a");
    assert!(first.1["items"].is_array());

    let completion_agent = Recorder::new(serde_json::json!({"verdicts": []}));
    let completion = EvaluatorActor::new(completion_agent.clone());
    completion
        .completion_review_with_design_docs("goal a", &[item("i1", "old")], Some("def a"), &[])
        .await;
    completion
        .completion_review_with_design_docs("goal b", &[item("i2", "new")], None, &[])
        .await;
    let inputs = completion_agent.inputs();
    assert_eq!(inputs.len(), 2, "completion review makes one call per ask");
    let first = cog_core::contract::prompt::split_contract(inputs[0].clone());
    let second = cog_core::contract::prompt::split_contract(inputs[1].clone());
    let contract = first
        .0
        .as_deref()
        .expect("completion review sends a stable contract");
    assert!(contract.contains("Judge whether each terminal description is true"));
    assert_eq!(
        first.0, second.0,
        "the completion contract moved between tasks"
    );
    assert!(first.1.get("contract").is_none());
    assert_eq!(first.1["goal"], "goal a");

    let fill_agent = Recorder::new(serde_json::json!({
        "summary": "s",
        "plan": {},
        "sub_tasks": [],
        "acceptance_criteria": [],
        "targets": [],
        "definition": "what counts as done",
        "items": [{"id": "i1", "terminal": "the world holds it", "now": "", "gap": ""}]
    }));
    PlannerActor::new(fill_agent.clone())
        .plan(&gate_task(), 1, None, None, None, None)
        .await;
    let inputs = fill_agent.inputs();
    assert_eq!(
        inputs.len(),
        2,
        "a plan missing now/gap buys the one fill_readings fallback"
    );
    let fill = cog_core::contract::prompt::split_contract(inputs[1].clone());
    let contract = fill
        .0
        .as_deref()
        .expect("fill_readings sends a stable contract");
    assert!(contract.contains("fill `now`"));
    assert!(fill.1.get("contract").is_none());
    assert!(fill.1["items"].is_array());

    let judged_agent = Recorder::new(serde_json::json!({
        "summary": "s",
        "plan": {},
        "sub_tasks": [],
        "acceptance_criteria": [],
        "targets": [],
        "definition": "what counts as done",
        "items": [{"id": "i1", "terminal": "the world holds it", "now": "", "gap": ""}]
    }));
    PlannerActor::new(judged_agent.clone())
        .plan_judged_downstream(&gate_task(), 1, None, None, None, None)
        .await;
    let inputs = judged_agent.inputs();
    assert_eq!(
        inputs.len(),
        2,
        "the judged planner path also buys the fill_readings fallback when cells are missing"
    );
    let fill = cog_core::contract::prompt::split_contract(inputs[1].clone());
    assert!(fill
        .0
        .as_deref()
        .is_some_and(|contract| contract.contains("fill `now`")));
}

/// Two prompts from every actor that assembles one, the second with a varying
/// half that differs from the first.
///
/// Returned as `(role, recorder, the field this role's varying half carries for
/// the work at hand)`. Shared by the two guards below, so that both read the
/// requests the same actors really build: a guard built on a hand-assembled
/// document would pass while the production path drifts away from it.
async fn two_prompts_from_every_actor() -> Vec<(&'static str, Arc<Recorder>, &'static str)> {
    let task = gate_task();
    let plan = serde_json::json!({"summary": "s", "sub_tasks": []});
    let generation = serde_json::json!({"content": "c", "artifacts": []});

    let mut roles: Vec<(&'static str, Arc<Recorder>, &'static str)> = Vec::new();

    let planner_agent = Recorder::new(serde_json::json!({"summary": "s", "sub_tasks": []}));
    let planner = PlannerActor::new(planner_agent.clone());
    for attempt in [1, 3] {
        planner.plan(&task, attempt, None, None, None, None).await;
    }
    roles.push(("planner", planner_agent, "task"));

    let generator_agent = Recorder::new(generation.clone());
    let generator = GeneratorActor::new(generator_agent.clone());
    for attempt in [1, 3] {
        generator
            .generate(&task, &plan, attempt, PreviousAttempt::default(), None)
            .await;
    }
    roles.push(("generator", generator_agent, "task"));

    let evaluator_agent = Recorder::new(serde_json::json!({"verdict": "pass"}));
    let evaluator = EvaluatorActor::new(evaluator_agent.clone());
    for history in [Vec::new(), vec![serde_json::json!({"verdict": "pass"})]] {
        evaluator
            .evaluate(&task, &plan, &generation, &history, &[], None)
            .await;
    }
    roles.push(("evaluator", evaluator_agent, "task"));

    roles
}

fn stable_half(input: serde_json::Value) -> String {
    let shown = input.to_string();
    cog_core::contract::prompt::split_contract(input)
        .0
        .unwrap_or_else(|| panic!("no stable half at all in {shown}"))
}

/// Every actor must hand its stable half over under the key the runtime reads,
/// and keep it out of the varying half.
///
/// The split is an agreement between two crates: the actors write it, the agent
/// runtime reads it (see `cog_core::contract::prompt`). Pinning only one side
/// would let the other drift silently — an actor that stops writing the key
/// keeps compiling, keeps running, and quietly returns to paying full price for
/// a prompt that never changes.
///
/// Two attempts are read per actor, because the property is a comparison.
/// Asserting only that the key is present would pass on a contract that carries
/// this attempt's goal, and on an actor that sends one document twice; and a
/// stable half that moved between attempts is worth nothing to the cache no
/// matter how well formed it is.
#[tokio::test]
async fn every_actor_hands_its_stable_half_over_under_the_contract_key() {
    for (role, agent, material) in two_prompts_from_every_actor().await {
        let inputs = agent.inputs();
        assert_eq!(inputs.len(), 2, "{role} was expected to send two documents");
        let split: Vec<_> = inputs
            .into_iter()
            .map(cog_core::contract::prompt::split_contract)
            .collect();

        let contract = split[0]
            .0
            .as_ref()
            .unwrap_or_else(|| panic!("{role} sent no stable half at all"));
        assert!(
            !contract.trim().is_empty(),
            "{role}'s stable half says nothing, so it caches nothing"
        );
        assert_eq!(
            split[0].0, split[1].0,
            "{role}'s stable half moved between two attempts, so nothing is cached"
        );

        for (attempt, (_, payload)) in split.iter().enumerate() {
            assert!(
                payload
                    .get(cog_core::contract::prompt::PROMPT_CONTRACT_KEY)
                    .is_none(),
                "{role} left the stable half in the varying half as well (attempt {attempt})"
            );
            // The varying half is still the varying half: what this attempt is
            // about has to reach the model somewhere.
            assert!(
                payload.get(material).is_some(),
                "{role} dropped {material} from the varying half (attempt {attempt})"
            );
        }
        assert_ne!(
            split[0].1, split[1].1,
            "{role} sent the same varying half twice, so the comparison above proves nothing"
        );
    }
}

/// The stable half names the answers the actor's own parser reads, spelled the
/// way that parser reads them.
///
/// Both halves of that agreement are on this side of the wire: the shape the
/// reply is deserialized into, and the words it is matched against. The contract
/// is the only place the model can learn them, so one word dropped leaves it
/// guessing — and the reader downstream will call the guess a decision.
/// Spelling counts as much as the word: a parser that matches `change_strategy`
/// reads `ChangeStrategy` as none of its alternatives, so a contract naming the
/// enum variant would have the model answer a word that lands on the default.
/// These strings are the parsers' own keys and match arms, not the type names.
#[tokio::test]
async fn every_stable_half_names_the_answers_its_own_parser_reads() {
    let parser_words: [(&str, &[&str]); 3] = [
        ("planner", &["summary", "sub_tasks"]),
        ("generator", &["content", "artifacts"]),
        ("evaluator", &["verdict", "feedback", "score", "criteria"]),
    ];

    let roles = two_prompts_from_every_actor().await;
    for (role, _, _) in &roles {
        assert!(
            parser_words.iter().any(|(r, _)| r == role),
            "{role} assembles a prompt but has no parser vocabulary pinned, so \
             nothing checks that the model is told what to answer"
        );
    }
    for (role, words) in parser_words {
        let agent = roles
            .iter()
            .find(|(r, _, _)| *r == role)
            .map(|(_, a, _)| a)
            .unwrap_or_else(|| panic!("{role} sent no document to read"));
        let contract = stable_half(agent.inputs()[0].clone());
        for word in words {
            assert!(
                contract.contains(word),
                "{role}'s stable half no longer names {word:?}, which its parser reads: {contract}"
            );
        }
    }
}

/// 每个角色的稳定半段只交答案的形状，不交一套判断标准。
///
/// 五个角色决定的都是平台自己没决定的事：分解成什么、交出什么、这活干得怎么样、
/// 这一轮往哪走、交付哪一条分支。交给它们的文档就是那个案子。稳定半段里再写一段
/// 「该怎么做」，等于平台把它刚问出去的决定自己做了：模型照抄一遍，判断却没有发
/// 生；而平台上真能判的那些（计划结构、变更形状、验收覆盖）都有各自的判据，判词
/// 会自己回到下一轮——写在这里的那一份既不会红，也不会跟着判据改。
///
/// 需要它们知道的只有答案的形状与解析器认的拼写。所以稳定半段就只有这两样，多出
/// 任何一个键都说明规则又以提示词的形式长回来了。
#[tokio::test]
async fn every_stable_half_carries_the_answer_shape_and_nothing_else() {
    let roles = two_prompts_from_every_actor().await;
    for role in ["planner", "generator", "evaluator"] {
        let agent = roles
            .iter()
            .find(|(r, _, _)| *r == role)
            .map(|(_, agent, _)| agent)
            .unwrap_or_else(|| panic!("{role} sent no document to read"));
        let contract: serde_json::Value =
            serde_json::from_str(&stable_half(agent.inputs()[0].clone()))
                .unwrap_or_else(|e| panic!("{role}'s stable half is not JSON: {e}"));
        let keys: std::collections::BTreeSet<&str> = contract
            .as_object()
            .unwrap_or_else(|| panic!("{role}'s stable half is not an object: {contract}"))
            .keys()
            .map(String::as_str)
            .collect();
        let expected: std::collections::BTreeSet<&str> = if role == "planner" {
            // planner 的四个 cell 定义是输入合同（world/now/terminal/gap 各是什么意思），
            // 不是判断规则；其余角色没有这格词表。
            [
                "contract_version",
                "definitions",
                "output_schema",
                "response_format",
            ]
            .into_iter()
            .collect()
        } else {
            ["contract_version", "output_schema", "response_format"]
                .into_iter()
                .collect()
        };
        assert_eq!(
            keys, expected,
            "{role}'s stable half carries more than the answer shape: {contract}"
        );
    }
}

/// 分解被要求在每一片上说清交什么，且说出的词就是任务行认的那个闭集。
///
/// 计划是平台自己的生产者：它比外部提交者更清楚每一片要交出哪种产物。字段一旦
/// 从契约里掉出去，模型就不会再答，任务行从此回到「没人说」——差分与判据那一侧
/// 全绿，因为问题不在读的那一端。
///
/// 判据是 `Deliverable::as_str` 的每个词都在契约里，不是某一句劝告在不在：
/// 「别从座位名反推」是一句话，没有东西检查它，契约里留着它只是每轮多付一句；
/// 词表才是任务行读得懂的那一半，缺一个词，生产者就会写出一个 `Deliverable::parse`
/// 不认的拼法，行上于是回到「说了一个认不出的词」。
#[tokio::test]
async fn the_planner_asks_each_sub_task_what_it_delivers() {
    let roles = two_prompts_from_every_actor().await;
    let agent = roles
        .iter()
        .find(|(role, _, _)| *role == "planner")
        .map(|(_, agent, _)| agent)
        .expect("planner 没有发过一份可读的文档");
    let contract = stable_half(agent.inputs()[0].clone());
    assert!(
        contract.contains("\"delivers\""),
        "分解契约不再问每一片交什么，任务行会退回「没人说」：{contract}"
    );
    for kind in [
        cog_core::Deliverable::Plan,
        cog_core::Deliverable::Change,
        cog_core::Deliverable::Judgement,
        cog_core::Deliverable::Answer,
        cog_core::Deliverable::WorkProduct,
    ] {
        assert!(
            contract.contains(kind.as_str()),
            "分解契约没有点名 `{}`，生产者写出的这个词任务行不认识：{contract}",
            kind.as_str()
        );
    }
}

/// No actor hands the model a role to play.
///
/// The agent that runs a step is a colleague with an identity of its own; the
/// step's contract is about the answer, not about who the model is. A stable
/// half that opens by assigning an identity fixes a persona in the half every
/// attempt reuses, so the whole run inherits it and the platform has decided,
/// in a prompt, who the agent is.
///
/// The predicate is a sentence that names an identity from its first words
/// (`You are the …`, `You are a …`, `You are an …`), read both from the
/// rendered stable half and from each string value inside it. It is not a
/// search for the substring "you are": these contracts legitimately say "the
/// work you are about to do", "the plan you are handed" and "you are not asked
/// whether the round passed", and a gate that cannot tell those from an
/// identity would be deleted the first time it fired on one.
#[tokio::test]
async fn no_actor_hands_the_model_a_role_to_play() {
    for (role, agent, _) in two_prompts_from_every_actor().await {
        let contract = stable_half(agent.inputs()[0].clone());
        if let Some(claim) = identity_claim(&contract) {
            panic!("{role}'s stable half tells the model who it is: {claim:?}");
        }
    }
    // A check that never fires is not a check. These are the openings this
    // pass removed, so a predicate that has gone blind to them would leave
    // every contract above green while the roles crept back in.
    for removed in [
        "You are the Planner actor. Produce a plan, NOT the change.",
        "You are the Generator actor in a Plan-Generate-Evaluate pipeline. Execute the plan.",
        "You are the Evaluator actor in a Plan-Generate-Evaluate pipeline. Judge the change.",
    ] {
        assert!(
            identity_claim(removed).is_some(),
            "the predicate no longer sees the role assignment it was written to remove: {removed:?}"
        );
    }
}

/// The first identity assignment in `text`, if any.
fn identity_claim(text: &str) -> Option<String> {
    fn claim_in(sentence: &str) -> Option<String> {
        let trimmed = sentence.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        ["you are the ", "you are a ", "you are an "]
            .iter()
            .any(|lead| lower.starts_with(lead))
            .then(|| trimmed.chars().take(100).collect())
    }
    fn walk(value: &serde_json::Value, found: &mut Option<String>) {
        match value {
            serde_json::Value::String(text) => {
                for sentence in text.split_inclusive(['.', '!', '?', '\n']) {
                    if found.is_none() {
                        *found = claim_in(sentence);
                    }
                }
            }
            serde_json::Value::Object(fields) => {
                for value in fields.values() {
                    walk(value, found);
                }
            }
            serde_json::Value::Array(items) => {
                for value in items {
                    walk(value, found);
                }
            }
            _ => {}
        }
    }

    for sentence in text.split_inclusive(['.', '!', '?', '\n']) {
        if let Some(claim) = claim_in(sentence) {
            return Some(claim);
        }
    }
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) {
        let mut found = None;
        walk(&parsed, &mut found);
        return found;
    }
    None
}

/// A refused change's hand-back names the files the gate objected to, and the
/// planner has to hold the new plan to them.
///
/// The hand-off writes `named_files` into the task payload; nothing else in the
/// rework task is specific to the refusal. Before this the planner re-derived the
/// file list from the checkout, so the one thing the gate knew for certain — the
/// paths the defect is in — was re-guessed, and a plan that named them again by
/// accident was indistinguishable from one that read the verdict.
///
/// The guard is a pair: the same call on a task without the field must not carry
/// the requirement. Asserting only the first half would pass on an actor that
/// wrote `required_targets` for everything, which would tell every ordinary
/// change to touch files it was never told about.
#[tokio::test]
async fn a_handed_back_change_carries_the_files_the_gate_named() {
    let reply = serde_json::json!({"summary": "s", "sub_tasks": []});

    let agent = Recorder::new(reply.clone());
    PlannerActor::new(agent.clone())
        .plan(&rework_task(), 1, None, None, None, None)
        .await;
    let contract = stable_half(agent.inputs()[0].clone());
    let parsed: serde_json::Value =
        serde_json::from_str(&contract).expect("the stable half of a planner prompt is JSON");
    assert_eq!(
        parsed["required_targets"],
        serde_json::json!(["crates/bootstrap/src/main.rs"]),
        "the planner was not told which files the gate refused the last attempt on: {contract}"
    );
    // The list is data, so the model also has to be told what it means and that
    // it is not a hint to search for.
    let instructions = parsed["instructions"].as_str().unwrap_or_default();
    assert!(
        instructions.contains("must appear in your targets"),
        "the file list arrived without the rule that makes it a requirement: {contract}"
    );

    // And a task that is not a hand-back carries none of it, byte for byte: the
    // field is the whole difference between "the gate named these" and "go find
    // the defect". Every ordinary self-evolution task takes this branch.
    let plain = Recorder::new(reply);
    PlannerActor::new(plain.clone())
        .plan(&gate_task(), 1, None, None, None, None)
        .await;
    let contract = stable_half(plain.inputs()[0].clone());
    let parsed: serde_json::Value = serde_json::from_str(&contract).unwrap();
    assert!(
        parsed.get("required_targets").is_none(),
        "an ordinary plan was handed a target list it was never given: {contract}"
    );
}

/// A task a path refusal comes back as: the same hand-back, with the cause that
/// says its file list is what the change must stay out of.
fn path_refused_task() -> cog_core::Task {
    cog_core::Task::new(
        "rework-change-2",
        cog_core::TaskType::Custom("change_rework".into()),
        serde_json::json!({
            "goal": "Rework the change with the goal itself, staying out of the paths that \
                     check refused: crates/change_ledger/tests/principle_ledger.rs",
            "evolution_mode": "generate_change",
            "task_kind": "change_rework",
            "rejection_cause": "forbidden_path",
            "failure_digest": "change touches non-contributable paths: \
                               crates/change_ledger/tests/principle_ledger.rs",
            "named_files": ["crates/change_ledger/tests/principle_ledger.rs"],
        }),
    )
}

/// A path refusal names the files the change may not touch, so the plan must not
/// be held to them.
///
/// The hand-back words its goal the way this test checks the contract is worded
/// — "staying out of the paths that check refused" — and the planner undid that
/// one step later: every hand-back's `named_files` became `required_targets`,
/// with an instruction that said the defect is in those files and the change has
/// to touch them. For a path refusal both halves are false, and a rework aimed
/// there is refused by the same gate again, which is what the retry count on
/// those tasks has been recording since the day they were queued.
///
/// Paired with the lint-refusal case above, which is the same payload with a
/// different cause and must keep its targets: the split is on the cause, not on
/// the presence of the field.
#[tokio::test]
async fn a_path_refusal_hands_the_planner_paths_to_stay_out_of() {
    let agent = Recorder::new(serde_json::json!({"summary": "s", "sub_tasks": []}));
    PlannerActor::new(agent.clone())
        .plan(&path_refused_task(), 1, None, None, None, None)
        .await;
    let contract = stable_half(agent.inputs()[0].clone());
    let parsed: serde_json::Value =
        serde_json::from_str(&contract).expect("the stable half of a planner prompt is JSON");
    assert!(
        parsed.get("required_targets").is_none(),
        "a path the change may not touch was handed over as a required target: {contract}"
    );
    let instructions = parsed["instructions"].as_str().unwrap_or_default();
    assert!(
        !instructions.contains("must appear in your targets"),
        "the refused path arrived with the rule that says to touch it: {contract}"
    );
    assert!(
        instructions.contains("crates/change_ledger/tests/principle_ledger.rs"),
        "the plan was not told which paths the previous attempt was refused on: {contract}"
    );
    assert!(
        instructions.contains(cog_core::CONTRIBUTABLE_SURFACES),
        "the plan was told to stay out without being told where it may work: {contract}"
    );
}

/// Two rounds of one loop are one request, so the upstream cache has to be able
/// to hold it.
///
/// The loop makes a fresh `Task` per outer round — new id, new timestamps — and
/// the document used to carry the whole record. Serialization is in key order,
/// `created_at` sorted ahead of everything the request is made of, and the
/// request was cloned from a context the round's own fields had already been
/// written into, so two rounds of one request disagreed twice over: once in the
/// task's bookkeeping and once inside the request itself.
///
/// Written as a comparison because that is the property: everything the two
/// rounds disagree about must sit *after* the request. The control below
/// reconstructs the assembly that used to be here from the same two rounds, so
/// the measurement is known to discriminate — a prefix that came out equal for
/// both shapes would pin nothing.
#[tokio::test]
async fn two_rounds_of_one_loop_share_the_request_byte_for_byte() {
    let base = serde_json::json!({
        "goal": "add a metric cell for the upstream pool",
        "evolution_mode": "generate_change",
        "signals": [{"id": "self-signal-alert-1", "kind": "alert"}],
    });
    let goal = "add a metric cell for the upstream pool";
    let plan = serde_json::json!({"summary": "s", "sub_tasks": []});

    // The loop's own two lines per round, and nothing else: a fresh task, the
    // round's fields written into `context`.
    let mut rendered = Vec::new();
    let mut as_it_used_to_be_built = Vec::new();
    for iteration in 1..=2u32 {
        let mut context = base.clone();
        if iteration > 1 {
            context["ralph_iteration"] = serde_json::json!(iteration);
            context["ralph_feedback"] = serde_json::json!("the change did not compile");
            context["ralph_strategy"] = serde_json::json!("Identical");
        }
        let mut input = base.clone();
        input["goal"] = serde_json::json!(goal);
        let task = cog_core::Task::new(
            format!("ralph-pipeline-{}", uuid::Uuid::new_v4()),
            cog_core::TaskType::Custom("ralph_pipeline_goal".into()),
            input,
        );

        let agent = Recorder::new(plan.clone());
        PlannerActor::new(agent.clone())
            .plan(&task, 1, None, None, None, None)
            .await;
        let (_, payload) = cog_core::contract::prompt::split_contract(agent.inputs()[0].clone());
        rendered.push(cog_core::contract::prompt::render_varying_half(&payload));

        // The assembly that used to be here: the whole task record, and the
        // request cloned from the context the round had already been written
        // into.
        as_it_used_to_be_built.push(cog_core::contract::prompt::render_varying_half(
            &serde_json::json!({"task": task, "context": context}),
        ));
    }

    let shared_prefix =
        |a: &str, b: &str| a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();

    // The request is everything up to `context`, which the runtime writes after
    // it. Two rounds must agree on all of it.
    let request_end = rendered[0]
        .find(",\"context\":")
        .expect("the runtime writes the request first");
    // Only a floor, not a measurement: the assertion below is the property. It
    // sits at 100 because the request stopped paying for the goal twice, which
    // took this one's from 203 to 155. The round's own fields still land after
    // this point, which is what the split has to guarantee.
    assert!(request_end > 100, "the request is {} bytes", request_end);
    assert_eq!(
        &rendered[0][..request_end],
        &rendered[1][..request_end],
        "two rounds of one request disagree before the attempt's own fields begin"
    );

    // The control: same two rounds, the old assembly. Its first differing byte
    // fell inside the request — that is the defect, and it is also what makes
    // the comparison above a measurement rather than a coincidence.
    let old = shared_prefix(&as_it_used_to_be_built[0], &as_it_used_to_be_built[1]);
    assert!(
        old < request_end,
        "the old assembly shared {old} of the request's {request_end} bytes, which \
         is not the defect this pins"
    );
}

/// 任务带来的原则要真的走到生成端的提示词里，而且落在稳定半边。
///
/// 稳定半边是可缓存的那一份：同一件任务重试时它逐字节相同。原则在这里而不是
/// 在每轮变化的那半，是因为「这一次受哪几条约束」不随尝试变化——它在提交时就
/// 定下了，重试只是又花一轮钱把它再说一遍。
///
/// 反过来的那半同样要紧：任务没带原则时，契约里不该出现这一块。空的块与没有
/// 块在这里是同一个意思（这一次没有原则被递进来），但一个空数组摆在模型眼前
/// 会被读成「这次不受任何约束」——那是一条它自己编出来的豁免。
#[tokio::test]
async fn principles_a_task_carries_reach_the_generators_task_layer() {
    let plan = serde_json::json!({"summary": "s", "sub_tasks": []});
    let reply = serde_json::json!({"content": "c", "artifacts": []});

    let mut carrying = gate_task();
    carrying.input[cog_core::INPUT_PRINCIPLES] = serde_json::json!([
        {"slug": "feedback_a", "lead": "先给结论：动手前先说这件事现在是什么样"}
    ]);
    let with_agent = Recorder::new(reply.clone());
    GeneratorActor::new(with_agent.clone())
        .generate(&carrying, &plan, 1, PreviousAttempt::default(), None)
        .await;

    let input = with_agent.inputs()[0].clone();
    let (contract, payload) = cog_core::contract::prompt::split_contract(input);
    let contract = contract.expect("stable L0 contract");
    let rendered = payload.to_string();
    assert!(
        rendered.contains("先给结论：动手前先说这件事现在是什么样"),
        "原则没有走到任务层提示词里：生成端仍然看不见任何一条项目原则。任务层是 {rendered}"
    );
    assert!(
        rendered.contains("binding"),
        "原则到了，但没有任何一句说它们是必须遵守的：模型读到的只是一份参考资料"
    );
    assert!(
        !contract.contains("先给结论") && !contract.contains("principles"),
        "原则属于 L1 任务层，不该进入跨任务不变的 L0 契约：{contract}"
    );

    let without_agent = Recorder::new(reply);
    GeneratorActor::new(without_agent.clone())
        .generate(&gate_task(), &plan, 1, PreviousAttempt::default(), None)
        .await;
    let input = without_agent.inputs()[0].clone();
    let (contract, payload) = cog_core::contract::prompt::split_contract(input);
    let contract = contract.unwrap_or_default();
    let shown = payload.to_string();
    assert!(
        !shown.contains("\"principles\"") && !contract.contains("\"principles\""),
        "任务没带原则，提示词里却出现了这一块——空的块会被读成「这次不受任何约束」。\
         任务层是 {shown}，契约是 {contract}"
    );

    let evaluator_agent = Recorder::new(
        serde_json::json!({"verdict": "pass", "score": 100, "feedback": "ok", "criteria": []}),
    );
    EvaluatorActor::new(evaluator_agent.clone())
        .evaluate(
            &carrying,
            &plan,
            &serde_json::json!({"content": "c", "artifacts": []}),
            &[],
            &[],
            None,
        )
        .await;
    let evaluator_input = evaluator_agent.inputs()[0].to_string();
    assert!(
        !evaluator_input.contains("feedback_a") && !evaluator_input.contains("先给结论"),
        "原则不该作为额外判据进入 evaluator 提示词：{evaluator_input}"
    );
}
