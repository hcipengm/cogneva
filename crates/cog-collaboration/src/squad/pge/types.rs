use cog_core::contract::llm::UpstreamFailure;
use cog_core::contract::outcome::{
    a_refusal_clears_on_its_own, CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS, EMPTY_GENERATION_PREFIX,
    ITERATION_BUDGET_EXHAUSTED_MARKER, MAX_ITERATIONS_STATUS, TERMINAL_ENV_FAILURE_PREFIX,
    UPSTREAM_UNAVAILABLE_PREFIX,
};
use serde::{Deserialize, Serialize};

/// Specification of a single atomic task produced by the Planner.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct TaskSpec {
    pub id: String,
    pub name: String,
    pub task_type: String,
    pub input: serde_json::Value,
    #[serde(alias = "blockedBy")]
    pub blocked_by: Vec<String>,
    /// 这一片自己的验收标准：说完与没说完拿什么判。
    ///
    /// 必须有这一格。分解门的判据是「工作包（没有人挂在它下面）要说得出怎样算
    /// 做完」，而计划这一侧此前只有**整份计划**一份 `acceptance_criteria`——没
    /// 有任何字段能把一条标准挂到某一片上。于是每一片到了入图那一刻都是空验收，
    /// 分解门按设计整份打回，而打回的理由读起来像「planner 质量差」：集群库实测
    /// （2026-11-04）六小时里 11 条分解全部因此判死，没有一条走到入图。
    ///
    /// 空着仍然是被拒的：这道门要的就是「说得出来」，不是「有一格」。所以这里
    /// 只是让计划**说得出**，不是把门放宽。
    #[serde(
        default,
        alias = "acceptance_criteria",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub acceptance: Vec<String>,
    /// 这一片交什么，由分解读这件活得出，闭集与任务行的 `delivers` 相同。
    ///
    /// 计划是平台自己的生产者：它比任何外部提交者都更清楚这一片要交出哪种产物，
    /// 让它在分解时说出来，任务行才能带着来源而不是「没人说」进入派发。说不出时
    /// 留空，入口落成 `Unstated`，不拿 `task_type`（座位）反推一个形状。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivers: Option<String>,
}

/// Output produced by a Planner agent.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct PlannerOutput {
    /// Human-readable plan summary.
    pub summary: String,
    /// Machine-consumable structured plan.
    pub plan: serde_json::Value,
    /// Atom tasks decomposed from the meta-task.
    ///
    /// **可缺省**：planner 交出来的是这一类的定义与每条待办的三格；要不要拆成
    /// 原子任务由执行面决定。缺这一格时按空列表读（自演化的计划本来就是空），
    /// 而不是把一份只写了定义的计划判成解析失败。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_tasks: Vec<TaskSpec>,
    /// Verifiable acceptance criteria the Evaluation stage must check one by one.
    /// Empty means the plan imposes no explicit gate and the evaluator falls back
    /// to its generic scoring rubric.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance_criteria: Vec<String>,
    /// Repository-relative paths this plan says the change will touch.
    ///
    /// Only the self-evolution plan declares these, and only because its
    /// evaluator judges the change deterministically: for that path the
    /// acceptance criteria are free text nobody reads, so "the change is about
    /// what the plan said it was about" needs a machine-readable carrier. The
    /// check is a set comparison against the diff's own targets — never a
    /// reading of prose, where a criterion like "must not touch Cargo.toml"
    /// starts with a path and would invert the question.
    ///
    /// The field lives on the type, not in the free-form `plan` object, because
    /// the plan reaches the evaluator as `serde_json::to_value(&plan)`: a key
    /// that is not a field here is dropped on the way and never read. Empty
    /// means the plan declared nothing, and every reader must then be inert —
    /// which is what keeps this additive for runtimes whose planner does not
    /// emit targets yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// 这一份计划要人做的那几条**待办**，每条只带三样：终态、现在、差距。
    ///
    /// 判词只读 `terminal`——它是讨论里说定的那段描述，允许散文；`acceptance_criteria`
    /// 与 `targets` 是同一件事的另外两份写法（一个说判什么、一个说要改哪），
    /// 三份并存就会漂：判的地方与改的地方对不上，而谁也不会红。这一格存在之后，
    /// 那两格只作为兼容输入读，不再作为判据。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<cog_core::contract::ledger_item::LedgerItem>,
    /// 这一类活是什么、这一类里怎样算做完——planner 交出来的**定义**，不是步骤表。
    ///
    /// 步骤表由执行的人自己排；定义才是判据审要对着读的那段话：它既约束「这一条
    /// 终态像不像这一类」，也约束「做完的样子」。没有它时判据只能就事论事。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
}

impl PlannerOutput {
    /// 这一份计划要判的那几条待办。
    ///
    /// 计划没写 `items` 时**不是空批**：那是「这一版 planner 的契约还没点名这一格」
    /// （部署侧的 prompt skill 决定答案形状，平台改不了它）。这时从每一片的
    /// `acceptance` 派生出待办——那本来就是这一片「怎样算做完」的那句话，判据仍是
    /// 它，只是换了个更窄的载体。派生出来的是**借用**：`items` 为空时，调用方用
    /// [`Self::derived_items`] 拿到那份借来的清单。
    pub fn ledger_items(&self) -> &[cog_core::contract::ledger_item::LedgerItem] {
        &self.items
    }

    /// 契约没点名 `items` 时，从每一片的 `acceptance` 派生出的待办。
    ///
    /// 返回空表示这一份计划既没有 `items`、也没有任何一片写了验收：那是真的没有
    /// 可判的东西，不是「全部通过」。
    pub fn derived_items(&self) -> Vec<cog_core::contract::ledger_item::LedgerItem> {
        self.sub_tasks
            .iter()
            .filter(|t| !t.acceptance.is_empty())
            .map(|t| cog_core::contract::ledger_item::LedgerItem {
                id: t.id.clone(),
                terminal: t.acceptance.join("\n"),
                now: String::new(),
                gap: String::new(),
                state: cog_core::contract::ledger_item::LedgerState::Open,
            })
            .collect()
    }

    /// 这一份计划要判的待办：契约写的优先，没写就从各片的验收派生。
    pub fn judged_items(&self) -> Vec<cog_core::contract::ledger_item::LedgerItem> {
        if self.items.is_empty() {
            self.derived_items()
        } else {
            self.items.clone()
        }
    }
}

/// 判据审的判词：这一条终态是不是「做完的样子」、能不能被证据判、是不是意图要的那件事。
///
/// 与完成判分开：完成判答「终态到了没有」，判据审答「这段描述本身立不立得住」。
/// 两问由两次不同的调用回答，谁都不替对方作证。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CriterionVerdict {
    /// 这一条待办。
    pub id: String,
    /// 立不立得住。
    pub ok: bool,
    /// 不成立时，缺的是什么（点名到「不是做完的样子 / 判不了 / 不是意图要的」哪一问）。
    #[serde(default)]
    pub reason: String,
    /// 完成判读过的设计文档引用：判词必须逐条记下 `doc_path + source_rev + sha256`，
    /// 缺一条或与任务引用不一致都不能算通过。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_docs_read: Vec<cog_core::DesignDocRef>,
}

#[cfg(test)]
mod ledger_items_tests {
    use super::*;

    /// 契约没点名 `items` 时，从每一片的 `acceptance` 派生：判据仍是那一句，
    /// 只是换了个更窄的载体。派生不出来（没有一片写了验收）就是空，不是「全过」。
    /// 只交定义与三格、完全不写 `sub_tasks` 的答案要读得回来：空列表。
    ///
    /// 拆不拆是执行面的事；解析器把「没写这一格」读成解析失败，等于把
    /// 「定义就是产出」的形状挡在门外。
    #[test]
    fn a_definition_only_answer_parses_with_no_sub_tasks() {
        let plan: PlannerOutput = serde_json::from_value(serde_json::json!({
            "summary": "s",
            "plan": {"approach": "one paragraph"},
            "definition": "这一类：每一轮都带着它需要的全部；做完＝每一轮都不缺",
            "items": [{
                "id": "N1",
                "terminal": "窗口里每一轮都带着它需要的全部",
                "now": "还没做",
                "gap": "缺的是：窗口装配",
                "state": "未落"
            }]
        }))
        .expect("只写定义与三格的计划要能解析");
        assert!(plan.sub_tasks.is_empty());
        assert!(plan.definition.is_some());
        assert_eq!(plan.items.len(), 1);
    }

    #[test]
    fn items_are_derived_from_the_acceptance_when_the_contract_names_none() {
        let mut plan = PlannerOutput {
            definition: None,
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: vec![TaskSpec {
                id: "t1".into(),
                name: "n".into(),
                task_type: "generate".into(),
                input: serde_json::json!({}),
                blocked_by: Vec::new(),
                acceptance: vec!["the answer names the exact version".into()],
                delivers: None,
            }],
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
        };
        let derived = plan.judged_items();
        assert_eq!(derived.len(), 1);
        assert_eq!(derived[0].id, "t1");
        assert_eq!(derived[0].terminal, "the answer names the exact version");

        plan.sub_tasks[0].acceptance.clear();
        assert!(
            plan.judged_items().is_empty(),
            "没有验收可派生的计划不该被读成「全部通过」"
        );
    }
}

/// Whether an in-band cause says this role produced nothing: the transport never
/// reached the upstream, tools never ran, or the loop spent its budget. One
/// predicate for every role output so the planner and the generator cannot
/// drift apart on which envelopes are placeholders.
///
/// This answers *presence*, not fate: a caller that finds a cause here has a
/// value that is not a deliverable and must not be acted on. Which fate the
/// cause is published under is [`declaration_for_cause`]'s question — the two
/// are deliberately apart, because the answer to this one is the same for a
/// 503 the upstream answered with and for a transport that never arrived.
fn names_a_deterministic_cause(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    // 两个名字都从声明处取：这里是判据、角色那边是产出，两边各自拼字时改一处
    // 不报错，判据就一直返回「没写原因」——与「这一跑没有原因」同形。
    t.contains(cog_core::contract::outcome::ENVIRONMENT_ERROR_PREFIX)
        || t.contains(ITERATION_BUDGET_EXHAUSTED_MARKER)
        // 窗口装不下任务输入时，模型每一轮收到的都是同一份请求：那一轮的产出
        // 与「预算花光」一样不是交付物，而它连原因都不会自己写出来。
        || t.contains(CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS)
        // 一直在读、被提醒过两次仍然不写：这一轮的产出同样不是交付物，而它
        // 连「我什么也没写」这句都不会自己说出来。
        || t.contains(cog_core::contract::outcome::NO_CHECKOUT_PROGRESS_STATUS)
}

/// The wire declaration an in-band cause is published under.
///
/// A cause whose text names a typed upstream refusal the environment can clear
/// on its own is published as [`UPSTREAM_UNAVAILABLE_PREFIX`]: the terminal
/// marker beside it would claim a fate the cause denies, on a row the retry
/// ladder is scheduling the next attempt for at that very moment — the retry
/// decision already reads the typed cause and keeps its retries, so the label
/// has to agree with it. The refusal's own name travels in the text either way,
/// so the reader loses nothing.
///
/// Every other cause keeps the terminal marker, including the ones carrying no
/// typed refusal at all: a prompt failure with nothing to name is exactly the
/// transport that never reached the upstream, which is what the marker was
/// coined for. A spent iteration budget is a fact about *this* run's own loop
/// and stays terminal even if a refusal happens to be quoted in the same text.
fn declaration_for_cause(text: &str) -> &'static str {
    if text
        .to_ascii_lowercase()
        .contains(ITERATION_BUDGET_EXHAUSTED_MARKER)
    {
        return TERMINAL_ENV_FAILURE_PREFIX;
    }
    // 同一个输入、同一个窗口，重来一次只会把同一份请求再发一遍，所以它和
    // 「预算花光」一样是终止性的——但它终止的理由不是「还需要更多轮」。
    if text
        .to_ascii_lowercase()
        .contains(CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS)
    {
        return TERMINAL_ENV_FAILURE_PREFIX;
    }
    // 同一条运行、同一批只读调用，重来一次只会把同样的读再跑一遍；它终止的
    // 理由是「这一轮没有动手」，不是「上游不可用」，所以也不并入 503 那一档。
    if text
        .to_ascii_lowercase()
        .contains(cog_core::contract::outcome::NO_CHECKOUT_PROGRESS_STATUS)
    {
        return TERMINAL_ENV_FAILURE_PREFIX;
    }
    match UpstreamFailure::named_in(text) {
        Some(cause) if a_refusal_clears_on_its_own(cause) => UPSTREAM_UNAVAILABLE_PREFIX,
        _ => TERMINAL_ENV_FAILURE_PREFIX,
    }
}

/// Whether a role output's `content` holds nothing at all: absent, or a string
/// of whitespace. Both are one observation — the envelope arrived and was empty
/// — and both must read the same way, or a generator that answers with a blank
/// string escapes the naming its null twin gets.
fn content_is_blank(content: &serde_json::Value) -> bool {
    match content {
        serde_json::Value::Null => true,
        serde_json::Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

/// The agent runtime's sentinel for a ReAct loop that spent its whole iteration
/// budget while tool calls were still pending, rendered as the in-band cause the
/// rest of the chain reads. `None` when the value is a normal role result.
///
/// The sentinel has no `content`, no `artifacts` and no `plan`, so a parser that
/// does not name it hands downstream an empty output that reads exactly like a
/// role which finished and had nothing to say. The real cause is local — the
/// budget ran out mid-exploration — and both the operator and the discovery
/// loop's backoff decision are reading that text, so it has to say so.
pub fn iteration_budget_exhausted_reason(value: &serde_json::Value) -> Option<String> {
    if value.get("status").and_then(|v| v.as_str()) != Some(MAX_ITERATIONS_STATUS) {
        return None;
    }
    let iterations = value
        .get("iterations")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let pending = value
        .get("pending_tool_calls")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    // Whether the model was asked straight out for an answer, and what came of
    // it. "Not asked" and "asked and still delivered nothing" are different
    // states: the first is a budget we chose, the second is the model having
    // nothing to hand over even with the tools taken away.
    let asked = match value.get("final_draft").and_then(|v| v.as_str()) {
        Some("empty") => "asked for a final draft without tools and produced nothing",
        Some("malformed") => {
            "asked for a final draft without tools and produced text with no deliverable in it"
        }
        Some("unavailable") => "the final-draft ask could not be made: the request itself failed",
        _ => "not asked for a final draft",
    };
    Some(format!(
        "{ITERATION_BUDGET_EXHAUSTED_MARKER}: the agent loop used its whole iteration budget \
         while tool calls were still pending (max_iterations={iterations}, \
         pending_tool_calls={pending}); {asked}; it stopped mid-exploration and wrote no deliverable"
    ))
}

/// 一角色交回的答案里，有没有**它自己**的失败原因（而不是对作品的判词）。
///
/// 两种形状都在这棵树里出现过：运行期写进来的预算对象
/// （[`iteration_budget_exhausted_reason`] 认得），以及角色自己在 `content` / `status`
/// 里报的确定性成因。完成判读的是 `verdicts`，这两种答案里都没有它；不回看这一层，
/// 它们会被折成「评委答了、但每条都没答」，于是预算花光的一跑照常买一遍修复与重试，
/// 而判词读作对作品的评价——没有人判过那份作品。
pub fn answer_names_its_own_cause(answer: &serde_json::Value) -> Option<serde_json::Value> {
    if iteration_budget_exhausted_reason(answer).is_some() {
        return Some(answer.clone());
    }
    for key in ["content", "status"] {
        if let Some(text) = answer.get(key).and_then(|v| v.as_str()) {
            if names_a_deterministic_cause(text) {
                return Some(serde_json::Value::String(text.to_string()));
            }
        }
    }
    None
}

/// 窗口连地板都装不下时这一轮的结局，渲染成链上读的那句原因。`None` 是正常结果。
///
/// 与「预算花光」分开写：那一个说的是「这一轮还需要更多轮」，处置是抬预算；
/// 这一个说的是「这个输入在这个窗口里读不出任何结果」，处置是改输入的大小
/// 或改窗口，抬多少轮都不会变。合成一句话就是让读的人再也分不出这两种。
pub fn context_floor_reason(value: &serde_json::Value) -> Option<String> {
    if value.get("status").and_then(|v| v.as_str()) != Some(CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS) {
        return None;
    }
    let budget = value.get("budget").and_then(|v| v.as_u64()).unwrap_or(0);
    let estimated = value.get("estimated").and_then(|v| v.as_u64()).unwrap_or(0);
    Some(format!(
        "{TERMINAL_ENV_FAILURE_PREFIX}: {CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS}: the task input alone \
         occupies an estimated {estimated} tokens against a {budget}-token context window, so every \
         tool result is evicted the moment it arrives and every turn re-sends the identical request; \
         this attempt read nothing and wrote nothing"
    ))
}

/// 一条运行半小时没动工作树、被提醒过两次时的结局，渲染成链上读的那句原因。
/// `None` 是正常结果。
///
/// 与「预算花光」分开写：那一个说的是「这一轮还需要更多轮」，处置是抬预算；
/// 这一个说的是「它有时间，只是没用在工作树上」，更多的轮数与更多的时间只会
/// 换来同一批只读调用。合成一句话就是让读的人再也分不出这两种。
pub fn no_checkout_progress_reason(value: &serde_json::Value) -> Option<String> {
    if value.get("status").and_then(|v| v.as_str())
        != Some(cog_core::contract::outcome::NO_CHECKOUT_PROGRESS_STATUS)
    {
        return None;
    }
    let calls = value
        .get("calls_since_change")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    Some(format!(
        "{TERMINAL_ENV_FAILURE_PREFIX}: {}: the run spent {calls} tool calls without changing the \
         checkout, was told twice that nothing had moved, and half an hour passed since its last \
         write; ending it here names the fact instead of leaving it to the task's whole wall clock",
        cog_core::contract::outcome::NO_CHECKOUT_PROGRESS_STATUS
    ))
}

impl PlannerOutput {
    /// True when the planner's prompt never reached its upstream, so the empty
    /// plan it reports is the transport failing rather than the planner
    /// deciding there is nothing to do. Both look identical to every downstream
    /// consumer — an empty plan is a valid plan — so the cause has to travel
    /// in-band.
    pub fn is_terminal_env_failure(&self) -> bool {
        match &self.plan {
            serde_json::Value::String(s) => names_a_deterministic_cause(s),
            _ => false,
        }
    }

    /// Failure reason in the wire format outer loops match on, carrying the
    /// planner's own error. `None` when the plan was actually produced.
    ///
    /// The declaration it opens with names the *cause*, not the fate: a refusal
    /// the environment can clear on its own comes out declared
    /// [`UPSTREAM_UNAVAILABLE_PREFIX`], and only a cause nothing ahead can
    /// change comes out declared terminal (see [`declaration_for_cause`]).
    /// Readers here decide by the reason's *presence* — the value is not a
    /// deliverable and must not be acted on — while the retry decision asks
    /// [`cog_core::contract::outcome::is_deterministic_failure`] about the same
    /// string.
    pub fn terminal_env_failure_reason(&self) -> Option<String> {
        if !self.is_terminal_env_failure() {
            return None;
        }
        match &self.plan {
            serde_json::Value::String(s) if !s.trim().is_empty() => Some(format!(
                "{}: {}",
                declaration_for_cause(s),
                s.trim()
            )),
            _ => Some(format!(
                "{TERMINAL_ENV_FAILURE_PREFIX}: planner produced no plan (environment/protocol failure)"
            )),
        }
    }
}

/// A named artifact produced by the Generator.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct Artifact {
    pub name: String,
    pub content: String,
    pub artifact_type: String,
}

/// True when an artifact is the self-evolution deliverable: a unified diff that
/// a later apply gate consumes verbatim.
///
/// Both the declared type and the file name are honoured because generators
/// emit both shapes. Every consumer of a change artifact asks through this one
/// function: an inline copy at each call site drifts, and a site that drifts
/// silently stops recognising artifacts (or starts recognising non-diffs) while
/// still compiling.
pub fn is_change_artifact(artifact_type: &str, name: &str) -> bool {
    artifact_type == "change" || name.to_lowercase().ends_with(".diff")
}

impl Artifact {
    pub fn is_change(&self) -> bool {
        is_change_artifact(&self.artifact_type, &self.name)
    }
}

/// Output produced by a Generator agent.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct GeneratorOutput {
    /// Primary output content.
    pub content: serde_json::Value,
    /// Named deliverables.
    pub artifacts: Vec<Artifact>,
}

impl GeneratorOutput {
    /// The output of a round that never reached the generator, or reached it and
    /// got nothing. Whoever returns this must also say why in its outcome: an
    /// empty output on its own is indistinguishable from a generator that ran
    /// and wrote nothing, which is the reading this constructor exists to not
    /// invite.
    pub fn none() -> Self {
        Self {
            content: serde_json::Value::Null,
            artifacts: Vec::new(),
        }
    }
}

/// Cause of a generator that answered with an envelope carrying neither content
/// nor artifacts, and named no cause of its own. One definition, so every
/// producer of this feedback — pipeline attempt, local repair, roundtable round
/// — reports the identical string.
///
/// It is a generation defect, not a transport one: the prompt reached the
/// upstream and the model replied with a well-formed empty envelope. Naming it
/// under the terminal prefix instead sent the learning chain after the
/// environment while the defect sat in what the generator wrote.
pub fn empty_envelope_reason() -> String {
    format!(
        "{EMPTY_GENERATION_PREFIX}: the generator returned an envelope with no content and no artifacts"
    )
}

/// Deterministic judgement of an empty envelope: one failed criterion that
/// states the observed fact, and a zero score so the stall detector reads the
/// flat reading it actually is.
///
/// There is nothing here for an evaluator to judge, so asking one buys an
/// inference call whose only possible content is "there is nothing to assess",
/// and files the attempt under that noise instead of under the fact.
pub fn empty_envelope_evaluation() -> EvaluationResult {
    let reason = empty_envelope_reason();
    EvaluationResult {
        verdict: Verdict::Fail,
        score: Some(0),
        criteria: vec![Criterion {
            name: "generation_is_non_empty".into(),
            score: 0,
            comment: reason.clone(),
        }],
        feedback: reason,
        details: None,
    }
}

/// Last-resort label for a run that ended through a terminal guard without any
/// role naming the cause. It does not point at an observed defect, and it must
/// not be spelled as one: naming a role here blames a role that may never have
/// been called for a cause that was simply lost in transit.
pub fn unnamed_terminal_reason() -> String {
    format!(
        "{TERMINAL_ENV_FAILURE_PREFIX}: the run ended on a deterministic failure but no role named the cause"
    )
}

impl GeneratorOutput {
    /// Structural defect of this run's change artifact, if any.
    ///
    /// A self-evolution run's deliverable is a unified diff that a later apply
    /// gate consumes verbatim. The evaluator is an LLM: it can judge whether
    /// the change looks right, but it cannot see that a hunk header's declared
    /// line counts disagree with the hunk body or that the diff's last line is
    /// unterminated, so it passes artifacts that `git apply` will reject.
    /// Naming the defect here lets the repair loop hand the exact structural
    /// mistake back to the generator instead of the artifact travelling
    /// downstream to die as an opaque "corrupt patch".
    pub fn change_artifact_defect(&self, task: &cog_core::Task) -> Option<String> {
        if !task.is_self_evolution() {
            return None;
        }
        self.artifacts.iter().find_map(|artifact| {
            if !artifact.is_change() {
                return None;
            }
            cog_core::diff_structural_defect(&artifact.content).map(|defect| {
                format!(
                    "change artifact '{}' is not an appliable unified diff: {}",
                    artifact.name, defect
                )
            })
        })
    }

    /// True when the generator returned an envelope with nothing in it: no
    /// content and no artifacts. The prompt was answered, so this is the
    /// generator failing to produce, never the transport failing to deliver.
    pub fn is_empty_envelope(&self) -> bool {
        self.artifacts.is_empty() && content_is_blank(&self.content)
    }

    /// True when the run failed for a deterministic environment/protocol
    /// reason, which only an in-band cause of its own can declare — tools that
    /// never executed, an explicit `environment_error`, a spent iteration
    /// budget. An empty envelope is not one of these: it names no cause, and
    /// nothing about it rules out the next attempt.
    pub fn is_terminal_env_failure(&self) -> bool {
        self.terminal_env_failure_reason().is_some()
    }

    /// Failure reason in the wire format outer loops match on, carrying the
    /// generator's own error when it has one. A prompt that never reached the
    /// upstream reports that failure. `None` for every other outcome — a run
    /// that produced something is not a failure, and a run that produced
    /// nothing without a cause of its own is named by
    /// [`empty_envelope_reason`], which is the repair loop's business and not a
    /// reason to stop.
    ///
    /// The declaration matches the cause rather than the blanket terminal
    /// marker: see [`declaration_for_cause`].
    pub fn terminal_env_failure_reason(&self) -> Option<String> {
        if !self.artifacts.is_empty() {
            return None;
        }
        let serde_json::Value::String(detail) = &self.content else {
            return None;
        };
        if !names_a_deterministic_cause(detail) {
            return None;
        }
        Some(format!(
            "{}: {}",
            declaration_for_cause(detail),
            detail.trim()
        ))
    }
}

/// Every repository-relative path the generation's unified diffs name, on
/// either side of the diff.
///
/// Read from the serialized generation, the same artifact list the change
/// validation reads, so the two answers cannot disagree about what the change
/// touched. Both sides of each diff count because a deletion names its file
/// where the content disappears: a change that removes the artifact a plan
/// declared still touched it.
pub fn change_targets(generation: &serde_json::Value) -> Vec<String> {
    let mut paths = Vec::new();
    let Some(artifacts) = generation.get("artifacts").and_then(|v| v.as_array()) else {
        return paths;
    };
    for artifact in artifacts {
        let artifact_type = artifact
            .get("artifact_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let name = artifact.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !is_change_artifact(artifact_type, name) {
            continue;
        }
        let Some(content) = artifact.get("content").and_then(|v| v.as_str()) else {
            continue;
        };
        for target in cog_core::parse_diff_targets(content) {
            if !paths.contains(&target.path) {
                paths.push(target.path);
            }
        }
    }
    paths
}

/// The plan's declared targets this change never touches, in the order the plan
/// declared them.
///
/// A plain set comparison, deliberately: it does not ask whether the change
/// satisfies the intent, only whether it went where the plan said it would. The
/// question it answers is the one the prose criteria could not — a plan naming
/// `README.md` and a change that only creates `crates/x/src/new.rs` disagree
/// here, and the generator is told both names. Extra paths are allowed: the plan
/// is a floor on coverage, not a ceiling on what the work turns out to need.
pub fn uncovered_targets(generation: &serde_json::Value, declared: &[String]) -> Vec<String> {
    let touched = change_targets(generation);
    declared
        .iter()
        .filter(|d| !touched.contains(d))
        .cloned()
        .collect()
}

/// The plan's declared targets, read from the serialized plan an evaluator is
/// handed.
///
/// The evaluator sees the plan as JSON rather than as [`PlannerOutput`], so the
/// read happens here instead of at the call site — but the field is on the type,
/// which is what makes the value survive `serde_json::to_value` on its way over.
/// A key that lived only in prose would never reach this function, and the check
/// built on it would be inert without ever saying so.
pub fn declared_targets(plan: &serde_json::Value) -> Vec<String> {
    plan.get("targets")
        .and_then(|v| v.as_array())
        .map(|entries| {
            entries
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// A single evaluation criterion.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct Criterion {
    pub name: String,
    pub score: u32,
    pub comment: String,
}

/// Verdict of an evaluation.
#[derive(Debug, Clone, Copy, Serialize, schemars::JsonSchema, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    #[default]
    Fail,
    Pass,
    Partial,
    NeedsReview,
    Retry,
}

impl<'de> serde::Deserialize<'de> for Verdict {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct VerdictVisitor;
        impl<'de> serde::de::Visitor<'de> for VerdictVisitor {
            type Value = Verdict;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a verdict string or boolean")
            }
            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match value.to_lowercase().as_str() {
                    "pass" | "passed" => Ok(Verdict::Pass),
                    "fail" | "failed" => Ok(Verdict::Fail),
                    "partial" => Ok(Verdict::Partial),
                    "needs_review" | "needsreview" => Ok(Verdict::NeedsReview),
                    "retry" => Ok(Verdict::Retry),
                    _ => Err(serde::de::Error::unknown_variant(
                        value,
                        &["pass", "fail", "partial", "needs_review", "retry"],
                    )),
                }
            }
            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                if value {
                    Ok(Verdict::Pass)
                } else {
                    Ok(Verdict::Fail)
                }
            }
        }
        deserializer.deserialize_any(VerdictVisitor)
    }
}

/// What one judgement contributes to consensus: the debate's own threshold
/// applied to it.
///
/// The threshold is a fraction of 100, and it is a gate rather than a hint: a
/// debate that would otherwise stop on two consecutive `Pass`es must not stop
/// on two passes the evaluator itself scored below the bar the debate declared.
/// Kept as four answers rather than a boolean because the reasons a judgement
/// fails to confirm consensus are separate observations — a `Pass` below the
/// floor, a `Pass` that reported no score to compare at all, and a judgement
/// that was not a `Pass` — and a caller that published one number for all three
/// could not tell a broken floor from a strict one.
///
/// A `Pass` with no score does not confirm: nothing about it shows it cleared
/// the floor, and a missing reading is not a satisfied one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsensusFloor {
    /// A `Pass` whose score is at or above the configured fraction of 100.
    Met,
    /// A `Pass` whose score is below it.
    NotMet,
    /// A `Pass` that carried no score at all.
    ScoreAbsent,
    /// A judgement that was not a `Pass`, so the floor was never the question.
    NotAPass,
}

/// Result of a single evaluation.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, PartialEq)]
pub struct EvaluationResult {
    #[serde(default)]
    pub verdict: Verdict,
    pub feedback: String,
    pub score: Option<u32>,
    pub criteria: Vec<Criterion>,
    pub details: Option<serde_json::Value>,
}

impl EvaluationResult {
    /// Whether the evaluator never judged anything because the environment took
    /// the call away from it: its own ReAct loop spent its whole iteration
    /// budget, or its prompt never reached the upstream.
    ///
    /// The raw payload is read structurally rather than by scanning the
    /// feedback: that feedback is prose about somebody else's work, so a
    /// deterministic-sounding failure named inside it is a judgement the
    /// evaluator made, not a cause the evaluator suffered. The cause a role
    /// carries for its own failed call lives in a *string* `details` value, the
    /// same shape [`PlannerOutput::is_terminal_env_failure`] gives its `plan`
    /// slot; the iteration budget arrives as the object the runtime wrote.
    ///
    /// Without this an unanswered call comes back as a bare `Fail` —
    /// indistinguishable from an evaluator that read the attempt and found it
    /// wanting — and buys a full round of local repairs plus every configured
    /// retry, none of which can judge anything either. It is also filed in the
    /// ledger and counted in the roundtable's consensus as a verdict on the
    /// work, which nobody ever judged.
    pub fn terminal_env_failure_reason(&self) -> Option<String> {
        if let Some(detail) = self.details.as_ref().and_then(serde_json::Value::as_str) {
            if names_a_deterministic_cause(detail) {
                return Some(format!(
                    "{}: evaluator {}",
                    declaration_for_cause(detail),
                    detail.trim()
                ));
            }
        }
        let cause = iteration_budget_exhausted_reason(self.details.as_ref()?)?;
        Some(format!("{TERMINAL_ENV_FAILURE_PREFIX}: evaluator {cause}"))
    }

    pub fn is_terminal_env_failure(&self) -> bool {
        self.terminal_env_failure_reason().is_some()
    }

    /// Deterministic gate: when the plan declared acceptance criteria, a Pass
    /// verdict is only credible if the evaluator actually reported a
    /// per-criterion judgement. A Pass without any criterion evidence means
    /// the declared gate was never checked — downgrade to Fail.
    pub fn enforce_criteria_evidence(&mut self, criteria_were_supplied: bool) {
        if criteria_were_supplied && self.verdict == Verdict::Pass && self.criteria.is_empty() {
            self.verdict = Verdict::Fail;
            self.feedback = format!(
                "acceptance criteria were declared but the evaluator passed without judging them; original feedback: {}",
                self.feedback
            );
        }
    }

    /// Deterministic gate on the artifact itself: a change that `git apply`
    /// cannot consume is not a deliverable, however sound the surrounding
    /// prose. The evaluator only judges intent, so a structurally broken diff
    /// would otherwise pass and be discovered — unattributably — at the apply
    /// gate much later. Downgrade a Pass to Fail and carry the precise defect
    /// into the feedback so the repair loop can fix it; when the verdict
    /// already failed, still append the defect so the repair sees both reasons.
    pub fn enforce_change_artifact_integrity(&mut self, defect: Option<String>) {
        let Some(defect) = defect else { return };
        if self.verdict == Verdict::Pass {
            self.verdict = Verdict::Fail;
            self.feedback = format!("{defect}; original feedback: {}", self.feedback);
        } else if !self.feedback.contains(&defect) {
            self.feedback = format!("{}; {defect}", self.feedback);
        }
    }

    /// Whether this judgement may be counted towards consensus, and when it may
    /// not, which of the reasons it was. See [`ConsensusFloor`].
    ///
    /// Deliberately a reading and not a rewrite: a `Pass` below the floor is
    /// still what the evaluator judged, and it keeps saying so in the history,
    /// on the board and to everything that learns from the run. The threshold
    /// is the debate's bar for confirming early, not the artifact's acceptance
    /// gate, and downgrading the verdict here would erase a judgement to record
    /// a decision about the debate.
    pub fn consensus_floor(&self, threshold: f64) -> ConsensusFloor {
        if self.verdict != Verdict::Pass {
            return ConsensusFloor::NotAPass;
        }
        match self.score {
            None => ConsensusFloor::ScoreAbsent,
            Some(score) if f64::from(score) >= threshold * 100.0 => ConsensusFloor::Met,
            Some(_) => ConsensusFloor::NotMet,
        }
    }
}

/// Why a round stopped without anyone judging anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StopCause {
    /// A role named a cause of its own: the prompt never reached its upstream,
    /// a tool pipeline broke, or a loop spent its budget before producing
    /// anything. Another round must fail identically, so the run stops instead
    /// of paying for it.
    Deterministic { reason: String },
    /// The generator answered the prompt with an envelope carrying neither
    /// content nor artifacts. It names no cause and rules out no retry: the
    /// round stops, the debate need not.
    EmptyEnvelope,
    /// Nothing ran at all: the debate was configured for zero iterations, or a
    /// round was configured for parallel branches and none of them started.
    /// Nothing failed and nothing was observed — a cause invented here would
    /// send a reader after a role that was never called.
    NotAttempted,
}

impl StopCause {
    /// The composed cause in the wire format the outer loops match on.
    pub fn reason(&self) -> String {
        match self {
            Self::Deterministic { reason } => reason.clone(),
            Self::EmptyEnvelope => empty_envelope_reason(),
            Self::NotAttempted => {
                "nothing was attempted, so nothing was produced and no role failed".to_string()
            }
        }
    }

    /// Whether this cause rules out the next attempt. An empty envelope does
    /// not: it is a generation defect a repair can act on.
    pub fn is_deterministic(&self) -> bool {
        matches!(self, Self::Deterministic { .. } | Self::NotAttempted)
    }
}

/// Whether a round that stopped without a judgement had anything to judge.
///
/// Kept apart from [`StopCause`] rather than folded into it, because "why it
/// stopped" and "was there a product" are two observations and either one
/// re-derived from the other misreads a caller that acts on it: a round whose
/// judge spent its budget *did* produce something, and a round that stopped
/// before the generator wrote a word did not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedProduct {
    /// Nothing to judge: the generator never ran, or what it wrote was the
    /// failure itself.
    None,
    /// A product exists and no judge ever saw it, because the judge is what
    /// failed.
    Unjudged,
}

/// What one round or one branch produced: either a judgement of a product, or
/// the reason it stopped and whether a product existed.
///
/// A round with no product has no judgement to carry, and inventing one is not
/// a bookkeeping detail. That verdict enters the debate history the next planner
/// and judge read, the merge that picks a winning branch, and the contributions
/// the reflection chain learns from — teaching all three a conclusion nobody
/// reached.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoundOutcome {
    /// A judge read a product and ruled on it.
    Judged { evaluation: EvaluationResult },
    /// The round ended without a judgement.
    Stopped {
        cause: StopCause,
        product: StoppedProduct,
    },
}

impl RoundOutcome {
    /// The judgement, when this round reached one.
    pub fn judgement(&self) -> Option<&EvaluationResult> {
        match self {
            Self::Judged { evaluation } => Some(evaluation),
            Self::Stopped { .. } => None,
        }
    }

    /// The composed cause when the round stopped on something no further round
    /// can change. `None` for a judged round and for an empty envelope, which
    /// rules out no retry. Reads through [`StopCause::is_deterministic`] so the
    /// two can never disagree about which causes those are.
    pub fn deterministic_stop(&self) -> Option<String> {
        match self {
            Self::Stopped { cause, .. } if cause.is_deterministic() => Some(cause.reason()),
            _ => None,
        }
    }

    /// The composed cause of any stop, deterministic or not. `None` when the
    /// round was judged.
    pub fn stop_reason(&self) -> Option<String> {
        match self {
            Self::Stopped { cause, .. } => Some(cause.reason()),
            Self::Judged { .. } => None,
        }
    }

    /// A round that stopped because the generator answered with an empty
    /// envelope. The cause is the round's own business; the debate decides for
    /// itself whether that is worth another round.
    pub fn empty_envelope() -> Self {
        Self::Stopped {
            cause: StopCause::EmptyEnvelope,
            product: StoppedProduct::None,
        }
    }
}

/// A single local repair cycle inside a pipeline attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalRepairAttempt {
    pub repair_iteration: u32,
    pub generation: GeneratorOutput,
    pub evaluation: EvaluationResult,
    pub feedback: String,
}

/// Result of a single parallel PGE branch in a roundtable iteration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PgeBranchResult {
    pub branch_id: u32,
    pub plan: PlannerOutput,
    pub generation: GeneratorOutput,
    pub outcome: RoundOutcome,
}

/// The highest-scoring branch among the ones a judge actually ruled on.
///
/// Only a judgement carries a score, so only judged branches can be ranked:
/// ranking the rest would read "nobody judged this" as a score of zero and let
/// an unjudged branch win a contest it never entered. Callers pass the judged
/// subset, which is also the set they had to find non-empty before ranking
/// anything at all.
pub fn best_scored<'a>(judged: &[&'a PgeBranchResult]) -> Option<&'a PgeBranchResult> {
    judged
        .iter()
        .copied()
        .max_by_key(|b| b.outcome.judgement().and_then(|e| e.score).unwrap_or(0))
}

/// 落选的那一份候选，和它为什么没成。
///
/// 「记得上一次试过什么、为什么没成」靠的就是这一格：选中的那一份进了产物，
/// 落选的若只剩一个 `branch_id`，下一轮读到的只有「试过」，没有「为什么没成」，
/// 同一个坑就会再踩一次。落选分两种，读数时分开：**判过但不如果**——带上它的
/// 判词与分；**没被判过**——明写没到判，不能读成「判了不通过」。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RejectedCandidate {
    pub branch_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    pub reason: String,
}

/// 一轮里除选中的那一份之外，每一份的去处。`chosen` 为 `None` 时（整轮没判成）
/// 每一支都算落选，各自的理由照写。
pub fn rejected_candidates(
    branches: &[PgeBranchResult],
    chosen: Option<u32>,
) -> Vec<RejectedCandidate> {
    branches
        .iter()
        .filter(|b| Some(b.branch_id) != chosen)
        .map(|b| match &b.outcome {
            RoundOutcome::Judged { evaluation } => RejectedCandidate {
                branch_id: b.branch_id,
                verdict: Some(evaluation.verdict),
                score: evaluation.score,
                reason: if evaluation.feedback.trim().is_empty() {
                    format!("{:?} without a stated reason", evaluation.verdict)
                } else {
                    evaluation.feedback.clone()
                },
            },
            RoundOutcome::Stopped { cause, product } => RejectedCandidate {
                branch_id: b.branch_id,
                verdict: None,
                score: None,
                reason: format!("no judgement: {} ({product:?})", cause.reason()),
            },
        })
        .collect()
}

/// 下一轮读到的历史：每一轮的产出、判词，与**落选的理由**。
///
/// 不把候选全文搬进来：候选本身的体积由各自的产物格带着，这里只回答
/// 「上一轮试过别的方式吗、为什么没过」。
pub fn round_history_doc(history: &[PgeRoundtableIteration]) -> Vec<serde_json::Value> {
    history
        .iter()
        .map(|h| {
            serde_json::json!({
                "iteration": h.iteration,
                "plan": &h.plan,
                "generation": &h.generation,
                "outcome": &h.outcome,
                "rejected": h.merge_summary.as_ref().map(|m| &m.rejected),
            })
        })
        .collect()
}

/// Strategy for merging parallel branch results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum BranchMergeStrategy {
    /// Pick the branch with the highest evaluation score.
    #[default]
    BestScore,
    /// Majority vote across branch verdicts.
    MajorityVote,
    /// Union artifacts and pick the best generation by score.
    UnionArtifacts,
    /// Delegate to a MergerActor LLM.
    Custom,
}

/// Summary of how parallel branches were merged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MergeSummary {
    /// The branch that was carried out. `None` when no branch reached a
    /// judgement and the round stopped: there was no selection to make, and a
    /// sentinel id would read as one.
    #[serde(default)]
    pub selected_branch_id: Option<u32>,
    pub strategy: BranchMergeStrategy,
    pub reasoning: String,
    /// 落选的每一份与它的理由：选中的进了产物，这些留在这里，下一轮从
    /// [`round_history_doc`] 里读到「试过什么、为什么没成」。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedCandidate>,
}

/// A single roundtable iteration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PgeRoundtableIteration {
    pub iteration: u32,
    pub plan: PlannerOutput,
    pub generation: GeneratorOutput,
    pub outcome: RoundOutcome,
    /// Parallel branch results that produced this iteration, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<PgeBranchResult>,
    /// How the branches were merged, if parallel branches were used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_summary: Option<MergeSummary>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planner_output_without_criteria_deserializes_to_empty() {
        let value = serde_json::json!({
            "summary": "s",
            "plan": {},
            "sub_tasks": []
        });
        let output: PlannerOutput = serde_json::from_value(value).unwrap();
        assert!(output.acceptance_criteria.is_empty());
    }

    #[test]
    fn planner_output_roundtrip_preserves_criteria() {
        let output = PlannerOutput {
            definition: None,
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: vec!["answer states the exact version".into()],
            targets: Vec::new(),
            items: Vec::new(),
        };
        let value = serde_json::to_value(&output).unwrap();
        let back: PlannerOutput = serde_json::from_value(value).unwrap();
        assert_eq!(back.acceptance_criteria, output.acceptance_criteria);
    }

    /// 一个真计划（哪怕内容为空）不是环境失败：空计划是合法计划，把它判成
    /// 环境故障会让正常的"无事可做"也终止整条链。
    #[test]
    fn an_empty_but_real_plan_is_not_an_environment_failure() {
        let output = PlannerOutput {
            definition: None,
            summary: "nothing to decompose".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
        };
        assert!(!output.is_terminal_env_failure());
        assert!(output.terminal_env_failure_reason().is_none());
    }

    /// 传输失败要能被识别成终止性环境失败，并且把真因带出去。
    #[test]
    fn a_plan_that_never_reached_its_upstream_carries_the_real_cause() {
        let output = PlannerOutput {
            definition: None,
            summary: "Planner prompt did not reach its upstream: HTTP 503".into(),
            plan: serde_json::Value::String(
                "environment_error: HTTP 503 upstream unavailable".into(),
            ),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
        };
        assert!(output.is_terminal_env_failure());
        let reason = output.terminal_env_failure_reason().unwrap();
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(reason.contains("HTTP 503 upstream unavailable"));
    }

    /// 角色写下的那一句与这里的判据是同一份拼法的两端。角色那边用契约层的
    /// 构造器写，这里用契约层的常量认；任一边换词，这条当场红，而不是等到
    /// 线上把「环境失败」读成「角色什么都没产出」。
    #[test]
    fn the_cause_a_role_writes_is_the_one_this_side_reads() {
        let content = cog_core::contract::outcome::environment_error_content("HTTP 503");
        assert!(
            names_a_deterministic_cause(&content),
            "契约层写的 `{content}` 这里认不出来：判据与产出已经不同名"
        );
        // 大小写不是这条契约的一部分：角色写的是小写，但文本会被套上各层
        // 前缀、再经 `to_ascii_lowercase` 才到这里，判据必须按折过的大小写比。
        assert!(names_a_deterministic_cause(&content.to_ascii_uppercase()));
    }

    /// 上游**答了话**的那一类不再被写成人不可及的终态。
    ///
    /// 同一个字符串在重试判定那里早就按 typed 因保留了重试（契约层自己的
    /// 用例钉着这条），标签必须跟着走——否则同一行上「终态」与「梯子正在
    /// 排下一次尝试」同时为真，读的人只能靠知道内情才能不信它。
    #[test]
    fn a_refusal_the_environment_can_clear_is_declared_unavailable_not_terminal() {
        let planner = |cause: &str| PlannerOutput {
            definition: None,
            summary: "planner prompt failed".into(),
            plan: serde_json::Value::String(format!(
                "environment_error: LLM upstream refused ({cause}): HTTP 503 upstream unavailable"
            )),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
        };

        // 环境自己会清掉的三档：占位关系不变（下游照样不能当交付物），但声明
        // 换成它自己的那一个，且与重试判定答同一句话。
        for cause in ["server_error", "rate_limited", "transport"] {
            let output = planner(cause);
            assert!(
                output.is_terminal_env_failure(),
                "{cause}: 带因的占位仍然是占位"
            );
            let reason = output.terminal_env_failure_reason().unwrap();
            assert!(
                reason.starts_with(UPSTREAM_UNAVAILABLE_PREFIX),
                "{cause}: {reason}"
            );
            assert!(
                !cog_core::contract::outcome::is_deterministic_failure(&reason),
                "{cause}: 标签与重试判定必须同意它，{reason}"
            );
        }

        // 拒绝本身就是结论的三档：仍然是终态声明，重试判定也同意。
        for cause in ["auth_rejected", "quota_exhausted", "bad_request"] {
            let reason = planner(cause).terminal_env_failure_reason().unwrap();
            assert!(
                reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX),
                "{cause}: {reason}"
            );
            assert!(
                cog_core::contract::outcome::is_deterministic_failure(&reason),
                "{cause}: {reason}"
            );
        }

        // 生成侧同一个判据：这一族的判定不按角色分叉。
        let generator = |cause: &str| GeneratorOutput {
            content: serde_json::Value::String(format!(
                "environment_error: LLM upstream refused ({cause}): HTTP 503 upstream unavailable"
            )),
            artifacts: Vec::new(),
        };
        assert!(generator("server_error")
            .terminal_env_failure_reason()
            .unwrap()
            .starts_with(UPSTREAM_UNAVAILABLE_PREFIX));
        assert!(generator("auth_rejected")
            .terminal_env_failure_reason()
            .unwrap()
            .starts_with(TERMINAL_ENV_FAILURE_PREFIX));
    }

    fn self_evolution_task() -> cog_core::Task {
        cog_core::Task::new(
            "t-1",
            cog_core::TaskType::Custom("self_evolution".into()),
            serde_json::json!({ "evolution_mode": "generate_change" }),
        )
    }

    fn plain_task() -> cog_core::Task {
        cog_core::Task::new(
            "t-2",
            cog_core::TaskType::Custom("summarize".into()),
            serde_json::json!({ "goal": "summarize" }),
        )
    }

    fn change_output(diff: &str) -> GeneratorOutput {
        GeneratorOutput {
            content: serde_json::json!({}),
            artifacts: vec![crate::squad::pge::types::Artifact {
                name: "changes.diff".into(),
                content: diff.into(),
                artifact_type: "change".into(),
            }],
        }
    }

    #[test]
    fn an_unappliable_change_artifact_is_named_as_a_defect() {
        let output = change_output(
            "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,15 +1,49 @@\n fn a() {}\n+fn b() {}\n",
        );
        let defect = output
            .change_artifact_defect(&self_evolution_task())
            .expect("a malformed diff must be reported");
        assert!(defect.contains("changes.diff"), "{defect}");
    }

    #[test]
    fn a_sound_change_artifact_has_no_defect() {
        let output = change_output("--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n");
        assert_eq!(output.change_artifact_defect(&self_evolution_task()), None);
    }

    #[test]
    fn a_plain_task_is_never_checked_for_change_integrity() {
        let output = change_output("not a diff at all");
        assert_eq!(output.change_artifact_defect(&plain_task()), None);
    }

    #[test]
    fn a_pass_over_an_unappliable_change_is_downgraded() {
        let mut evaluation = EvaluationResult {
            verdict: Verdict::Pass,
            feedback: "looks correct".into(),
            score: Some(95),
            criteria: Vec::new(),
            details: None,
        };
        evaluation.enforce_change_artifact_integrity(Some("hunk header miscounts".into()));
        assert_eq!(evaluation.verdict, Verdict::Fail);
        assert!(evaluation.feedback.contains("hunk header miscounts"));
        assert!(evaluation.feedback.contains("looks correct"));
    }

    /// The same spent budget on the third role. Read as an ordinary payload it
    /// is a `Fail` with empty feedback — indistinguishable from an evaluator
    /// that read the attempt and rejected it — so the run repairs towards
    /// nothing and re-judges with the same budget.
    #[test]
    fn an_exhausted_evaluator_is_not_read_as_a_bare_fail() {
        let parsed = crate::squad::pge::roundtable::parse_evaluation_result(&serde_json::json!({
            "status": MAX_ITERATIONS_STATUS,
            "iterations": 5,
            "pending_tool_calls": 1
        }));
        // The shape-level fallback is what makes this reachable at all: the
        // sentinel has no `feedback`, so it lands in `details` intact.
        assert_eq!(
            parsed.details,
            Some(serde_json::json!({
                "status": MAX_ITERATIONS_STATUS,
                "iterations": 5,
                "pending_tool_calls": 1
            }))
        );
        let reason = parsed
            .terminal_env_failure_reason()
            .expect("an evaluator that judged nothing did not reject anything");
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("evaluator") && reason.contains("iteration budget"),
            "the reason must say which role spent what, got: {reason}"
        );
    }

    /// 评委调用本身失败时，角色把真因按同一条线格带进 `details` 的字符串里
    /// ——与 planner 的 `plan`、generator 的 `content` 是同一个形状。它必须被
    /// 认成「没判定」；只有字符串确实点名了确定性病因时才算，模特写进
    /// `details` 的散文（对象）不参与这条判据。
    #[test]
    fn a_carried_upstream_error_on_the_evaluator_is_not_a_verdict() {
        let mut result = EvaluationResult {
            verdict: Verdict::Fail,
            feedback: "Evaluator prompt did not reach its upstream".into(),
            score: None,
            criteria: Vec::new(),
            details: Some(serde_json::Value::String(
                cog_core::contract::outcome::environment_error_content(
                    "HTTP 503 upstream unavailable",
                ),
            )),
        };
        let reason = result
            .terminal_env_failure_reason()
            .expect("a call that never reached its upstream judged nothing");
        assert!(
            reason.contains("HTTP 503 upstream unavailable"),
            "the real cause must survive into the reason, got: {reason}"
        );
        assert!(
            reason.contains("evaluator"),
            "the reason must name which role did not answer, got: {reason}"
        );

        // A string that names no cause is not a declaration, and an object
        // payload is the evaluator's own review rather than its own failure.
        result.details = Some(serde_json::Value::String("looks fine to me".into()));
        assert_eq!(result.terminal_env_failure_reason(), None);
        result.details = Some(serde_json::json!({"environment_error": "mentioned in a review"}));
        assert_eq!(result.terminal_env_failure_reason(), None);
    }

    /// What came of asking the model straight out for an answer is part of the
    /// cause. "Never asked", "asked and silent", "asked and answered with words
    /// that hold no deliverable" and "the ask itself failed" are four states,
    /// and one string for all four cannot tell a budget we chose to end from a
    /// model that had nothing to hand over with the tools taken away.
    #[test]
    fn the_ways_a_spent_budget_can_end_each_read_differently() {
        let of = |final_draft: Option<&str>| {
            let mut value = serde_json::json!({
                "status": MAX_ITERATIONS_STATUS,
                "iterations": 1,
                "pending_tool_calls": 2
            });
            if let Some(v) = final_draft {
                value["final_draft"] = serde_json::Value::String(v.into());
            }
            value
        };
        let all: Vec<String> = [None, Some("empty"), Some("malformed"), Some("unavailable")]
            .into_iter()
            .map(|state| iteration_budget_exhausted_reason(&of(state)).unwrap())
            .collect();

        for (i, a) in all.iter().enumerate() {
            for b in all.iter().skip(i + 1) {
                assert_ne!(a, b, "two different end states read the same: {a}");
            }
            assert!(
                names_a_deterministic_cause(a),
                "a spent budget is terminal however the ask went: {a}"
            );
        }
    }

    /// The evaluator's feedback is prose about somebody else's work. An
    /// evaluator complaining that a change mishandles an environment error is
    /// making a judgement — reading that as the evaluator's own cause would
    /// turn a substantive review into a non-retryable environment failure.
    #[test]
    fn an_evaluator_judging_an_environment_error_is_still_judging() {
        let parsed = crate::squad::pge::roundtable::parse_evaluation_result(&serde_json::json!({
            "verdict": "fail",
            "feedback": "the change mishandles environment_error and tool_pipeline_broken cases",
            "score": 10
        }));
        assert!(
            parsed.terminal_env_failure_reason().is_none(),
            "a judgement about the environment is not the evaluator failing on the environment"
        );
    }

    #[test]
    fn an_already_failed_verdict_still_learns_the_defect() {
        let mut evaluation = EvaluationResult {
            verdict: Verdict::Fail,
            feedback: "criteria not met".into(),
            score: Some(20),
            criteria: Vec::new(),
            details: None,
        };
        evaluation.enforce_change_artifact_integrity(Some("hunk header miscounts".into()));
        assert_eq!(evaluation.verdict, Verdict::Fail);
        assert!(evaluation.feedback.contains("criteria not met"));
        assert!(evaluation.feedback.contains("hunk header miscounts"));
    }

    #[test]
    fn a_sound_artifact_leaves_a_pass_untouched() {
        let mut evaluation = EvaluationResult {
            verdict: Verdict::Pass,
            feedback: "looks correct".into(),
            score: Some(95),
            criteria: Vec::new(),
            details: None,
        };
        evaluation.enforce_change_artifact_integrity(None);
        assert_eq!(evaluation.verdict, Verdict::Pass);
        assert_eq!(evaluation.feedback, "looks correct");
    }

    fn pass_result(criteria: Vec<Criterion>) -> EvaluationResult {
        EvaluationResult {
            verdict: Verdict::Pass,
            feedback: "looks good".into(),
            score: Some(90),
            criteria,
            details: None,
        }
    }

    #[test]
    fn pass_without_criterion_evidence_is_downgraded_when_criteria_supplied() {
        let mut result = pass_result(Vec::new());
        result.enforce_criteria_evidence(true);
        assert_eq!(result.verdict, Verdict::Fail);
    }

    #[test]
    fn pass_with_criterion_evidence_stays_pass() {
        let mut result = pass_result(vec![Criterion {
            name: "c1".into(),
            score: 100,
            comment: "met".into(),
        }]);
        result.enforce_criteria_evidence(true);
        assert_eq!(result.verdict, Verdict::Pass);
    }

    #[test]
    fn no_declared_criteria_leaves_unevidenced_pass_alone() {
        let mut result = pass_result(Vec::new());
        result.enforce_criteria_evidence(false);
        assert_eq!(result.verdict, Verdict::Pass);
    }

    #[test]
    fn the_floor_is_the_boundary_itself() {
        // 0.8 of 100 is 80, and 80 clears it: a bar stated as "at or above" that
        // refused its own boundary would make the shipped default stricter than
        // the evaluator's own pass rule, which names the same 80.
        let mut result = pass_result(Vec::new());
        result.score = Some(80);
        assert_eq!(result.consensus_floor(0.8), ConsensusFloor::Met);

        result.score = Some(79);
        assert_eq!(result.consensus_floor(0.8), ConsensusFloor::NotMet);
    }

    #[test]
    fn a_pass_with_no_score_does_not_clear_the_floor() {
        let mut result = pass_result(Vec::new());
        result.score = None;
        assert_eq!(result.consensus_floor(0.1), ConsensusFloor::ScoreAbsent);
    }

    #[test]
    fn a_judgement_that_is_not_a_pass_is_not_a_floor_question() {
        let mut result = pass_result(Vec::new());
        result.verdict = Verdict::Fail;
        // A score far above the bar does not make a Fail clear the floor: the
        // verdict is the evaluator's reading of the work, and consensus is
        // built out of passes, not out of high scores attached to failures.
        result.score = Some(95);
        assert_eq!(result.consensus_floor(0.8), ConsensusFloor::NotAPass);
    }

    #[test]
    fn the_floor_does_not_rewrite_the_verdict_it_reads() {
        let mut result = pass_result(Vec::new());
        result.score = Some(10);
        assert_eq!(result.consensus_floor(0.8), ConsensusFloor::NotMet);
        assert_eq!(
            result.verdict,
            Verdict::Pass,
            "the floor decides whether the debate confirms; it does not overrule the judge"
        );
        assert_eq!(result.score, Some(10));
    }

    #[test]
    fn carried_upstream_error_is_the_reported_reason() {
        // What the generator now emits when its prompt never reached an upstream.
        let output = GeneratorOutput {
            content: serde_json::Value::String(
                "environment_error: Agent execution error: API error: upstream unavailable".into(),
            ),
            artifacts: Vec::new(),
        };
        let reason = output.terminal_env_failure_reason().unwrap();
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("upstream unavailable"),
            "the real cause must survive into the reason, got: {reason}"
        );
        assert_ne!(reason, empty_envelope_reason());
    }

    /// An envelope with nothing in it and no cause of its own is the
    /// generator's own defect, not the transport's: the prompt was answered.
    /// It names no observed cause, so it must not be filed as a terminal
    /// environment failure — that reading ends the retries on the strength of
    /// a fact nobody saw, and points the reader at the upstream while the
    /// defect is in what the generator wrote.
    #[test]
    fn a_bare_empty_output_is_a_generation_defect_not_a_transport_one() {
        let output = GeneratorOutput {
            content: serde_json::Value::Null,
            artifacts: Vec::new(),
        };
        assert!(output.is_empty_envelope());
        assert!(!output.is_terminal_env_failure());
        assert_eq!(output.terminal_env_failure_reason(), None);
    }

    /// The same empty envelope with whitespace instead of `null` — the other
    /// shape a model writes when it means "nothing".
    #[test]
    fn a_whitespace_only_output_is_the_same_empty_envelope() {
        let output = GeneratorOutput {
            content: serde_json::Value::String("   \n".into()),
            artifacts: Vec::new(),
        };
        assert!(output.is_empty_envelope());
        assert!(!output.is_terminal_env_failure());
    }

    /// The ReAct runtime returns this sentinel when the loop runs out of
    /// iterations with tool calls still pending — the model was still reading
    /// and testing when the budget ended, so no artifact ever got a chance to
    /// be written. The cause is the budget, not the environment, and the
    /// reason has to say so: the generic wording sends the operator to look
    /// at the upstream while the run was failing locally.
    #[test]
    fn an_exhausted_iteration_budget_names_the_budget_not_the_environment() {
        let output = crate::squad::pge::roundtable::parse_generator_output(&serde_json::json!({
            "status": "max_iterations_reached",
            "iterations": 10,
            "pending_tool_calls": 2
        }));
        let reason = output
            .terminal_env_failure_reason()
            .expect("retrying with the same budget exhausts it the same way: not retryable");
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("iteration budget"),
            "the reason must name the budget, got: {reason}"
        );
        assert!(
            reason.contains("max_iterations_reached") || reason.contains("10"),
            "the reason must carry the observed numbers, got: {reason}"
        );
        assert_ne!(
            reason,
            empty_envelope_reason(),
            "a budget exhaustion is not a generator that chose to produce nothing"
        );
    }

    /// 窗口装不下任务输入时那一轮读不到任何东西，它也不该被读成「这个角色
    /// 看过目标、觉得没什么可做」。
    ///
    /// 与上一条分开判：两者的处置相反。预算花光要抬预算，窗口装不下要改输入
    /// 或改窗口——把后者也写成「预算花光」，读的人会去抬一个抬多少都没用的数。
    #[test]
    fn a_window_that_cannot_hold_the_input_names_the_window_not_the_budget() {
        let sentinel = serde_json::json!({
            "status": CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS,
            "budget": 64000,
            "estimated": 66368,
            "iterations": 1
        });
        let output = crate::squad::pge::roundtable::parse_generator_output(&sentinel);
        let reason = output
            .terminal_env_failure_reason()
            .expect("同一个输入配同一个窗口，重来一次是同一条死路: not retryable");
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("66368") && reason.contains("64000"),
            "the reason must carry the observed numbers, got: {reason}"
        );
        assert!(
            !reason.contains(ITERATION_BUDGET_EXHAUSTED_MARKER),
            "窗口装不下不是「还需要更多轮」: {reason}"
        );

        let plan = crate::squad::pge::roundtable::parse_planner_output(&sentinel, "修好它");
        assert!(
            plan.plan
                .as_str()
                .is_some_and(|text| text.contains("context_floor")),
            "计划这一侧也一样：空计划是合法计划，不说原因就读成「看过、没什么可做」: {}",
            plan.plan
        );
    }

    /// 一条跑了半小时只读、被提醒过两次仍然没写东西的运行，也不是「这个角色
    /// 看过目标、觉得没什么可做」。
    ///
    /// 与「窗口装不下」「预算花光」都分开判：那两种缺的是窗口或轮数，这一种缺的
    /// 是动手——抬预算、抬轮数都不会让它写下一个字节。
    #[test]
    fn a_run_that_never_touched_the_checkout_names_that_and_not_a_spent_budget() {
        let sentinel = serde_json::json!({
            "status": cog_core::contract::outcome::NO_CHECKOUT_PROGRESS_STATUS,
            "calls_since_change": 118,
            "iterations": 41
        });
        let output = crate::squad::pge::roundtable::parse_generator_output(&sentinel);
        let reason = output
            .terminal_env_failure_reason()
            .expect("同一批只读调用重来一次也只会再读一遍: not retryable");
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("118"),
            "the reason must carry the reading that stopped it, got: {reason}"
        );
        assert!(
            !reason.contains(cog_core::contract::outcome::ITERATION_BUDGET_EXHAUSTED_MARKER),
            "没有动手不是「还需要更多轮」: {reason}"
        );
        assert!(
            !reason.contains(CONTEXT_FLOOR_EXCEEDS_WINDOW_STATUS),
            "窗口装得下，缺的不是窗口: {reason}"
        );

        let plan = crate::squad::pge::roundtable::parse_planner_output(&sentinel, "修好它");
        assert!(
            plan.plan
                .as_str()
                .is_some_and(|text| text.contains("no_checkout_progress")),
            "计划这一侧也一样：不说原因就读成「看过、没什么可做」: {}",
            plan.plan
        );
    }

    /// An empty plan is a valid plan, so a planner that ran out of iterations
    /// is the same trap on the plan side: unnamed, it reads as a planner that
    /// considered the goal and had nothing to propose, and the generator is
    /// then asked to implement that nothing.
    #[test]
    fn a_planner_that_ran_out_of_iterations_is_not_read_as_an_empty_plan() {
        let output = crate::squad::pge::roundtable::parse_planner_output(
            &serde_json::json!({
                "status": MAX_ITERATIONS_STATUS,
                "iterations": 10,
                "pending_tool_calls": 4
            }),
            "edit the workspace",
        );
        let reason = output
            .terminal_env_failure_reason()
            .expect("the same budget fails the same way on a retry: not retryable");
        assert!(reason.starts_with(TERMINAL_ENV_FAILURE_PREFIX));
        assert!(
            reason.contains("iteration budget") && reason.contains("max_iterations=10"),
            "the reason must name the budget and the observed numbers, got: {reason}"
        );
    }

    #[test]
    fn artifacts_present_is_not_a_terminal_failure() {
        let output = GeneratorOutput {
            content: serde_json::Value::String("environment_error".into()),
            artifacts: vec![Artifact {
                name: "changes.diff".into(),
                content: "diff --git a/x b/x".into(),
                artifact_type: "change".into(),
            }],
        };
        assert!(output.terminal_env_failure_reason().is_none());
    }
}
