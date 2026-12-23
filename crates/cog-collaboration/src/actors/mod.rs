pub mod context_builder;
pub mod evaluator;
pub mod generator;
pub mod ledger;
pub mod planner;
pub mod prompt_skill;

pub use context_builder::StandardTaskContextBuilder;
pub use evaluator::EvaluatorActor;
pub use generator::{GeneratorActor, PreviousAttempt};
pub use planner::PlannerActor;
pub use prompt_skill::{apply_prompt_skill, resolve_prompt_skill, SKILL_SCHEMA_RESOURCE};

/// Assemble the document handed to the agent: the two halves must arrive as two
/// halves.
///
/// `contract` is everything that states what to produce and does not move from
/// one attempt to the next — the role's instructions, its output schema, the
/// change-format contract. `context` is everything about *this* attempt. The
/// runtime renders the contract first (see `cog_core::contract::prompt`); the
/// two must not be flattened into one map, because a map serializes in key
/// order and the attempt-varying fields sort to the front, which would put a
/// byte that changes on every attempt inside the model's first few characters.
pub(crate) fn actor_input(
    task: &cog_core::Task,
    contract: serde_json::Value,
    context: serde_json::Value,
) -> serde_json::Value {
    let mut request = request_half(task);
    drop_repeated_goal(&mut request, &context);
    let context = drop_repeated_input(&request, context);
    with_contract(
        serde_json::json!({
            "task": request,
            "context": context,
        }),
        contract,
    )
}

/// 同一段字在一份请求里出现两次时，只留那份没人能删掉的。
///
/// 上下文构建器把整份 `task.input` 抄进了 `context.input`，而它同时又把这些
/// 字段提到 `context` 顶层：2026-11-06 实测一件自进化任务的生成请求体 152,559
/// 字节，其中 32,551 字节的 `goal` 与 32,045 字节的 `failure_log` 各出现两次
/// ——**43% 的请求体是同一段字的第二份**。这不只是多付 token：这份任务输入的
/// 估算占用 66,368 token，超过了 64,000 的窗口，于是窗口的地板（system 与首条
/// user）自己就放不下，之后每一条工具结果加进来都被立刻裁掉，模型每一轮收到的
/// 是同一份请求、看不到自己上一步的任何结果，直到把预算跑光（同一天实测同一个
/// 请求体被原样发了 1,563 次，一小时零产出）。
///
/// 删的是 `context.input` 里那一份，因为另一份在 `context` 顶层或 `task.input`
/// 里——读的人照旧读得到，模型看到的文字不多不少。只在逐字节相同时删：值不同
/// 就是两个字段，不是一个字段的两份。
fn drop_repeated_input(
    request: &serde_json::Value,
    mut context: serde_json::Value,
) -> serde_json::Value {
    let Some(inner) = context.get("input").and_then(|i| i.as_object()) else {
        return context;
    };
    let mut repeated: Vec<String> = Vec::new();
    for (key, value) in inner {
        let elsewhere_in_context = context.get(key).is_some_and(|top| top == value);
        let in_request = request
            .get("input")
            .and_then(|i| i.get(key))
            .is_some_and(|top| top == value);
        if elsewhere_in_context || in_request {
            repeated.push(key.clone());
        }
    }
    if repeated.is_empty() {
        return context;
    }
    if let Some(inner) = context.get_mut("input").and_then(|i| i.as_object_mut()) {
        for key in &repeated {
            inner.remove(key);
        }
        // 一条都不剩就不再留一个空壳：`context.input` 在这里是一个值的副本，
        // 副本被删光了，留个 `{}` 只会让读者以为任务输入本来就是空的。
        if inner.is_empty() {
            if let Some(fields) = context.as_object_mut() {
                fields.remove("input");
            }
        }
    }
    context
}

/// 请求半边与上下文半边都写着同一个 goal 时，只留上下文那一份。
///
/// 上下文构建器把 `task.input.goal` 原样抄进 `context.goal`，于是每个请求里
/// 它出现两次——2026-11-02 实测一件自进化任务的 planner 请求体 60,341 字节，
/// 其中 6,322 字节是这同一段文字的第二次。三条角色的答案契约都写着「读
/// `context.goal`」，没有一条读 `task.input.goal`，所以删的是请求那半的这一份：
/// 契约里每一句都仍然指着存在的字段，模型看到的文本一字不少。
///
/// 只在两份逐字节相同时删。自定义上下文构建器写了别的 goal 时不删——那时两份
/// 不是重复，是两个不同的值。
fn drop_repeated_goal(request: &mut serde_json::Value, context: &serde_json::Value) {
    let Some(repeated) = context
        .get("goal")
        .zip(request.get("input").and_then(|i| i.get("goal")))
        .map(|(in_context, in_request)| in_context == in_request)
    else {
        return;
    };
    if !repeated {
        return;
    }
    if let Some(input) = request.get_mut("input").and_then(|i| i.as_object_mut()) {
        input.remove("goal");
    }
}

/// The part of a task that is the request, as opposed to the record of it.
///
/// The whole `Task` used to be written here. It is not a request: it carries the
/// id, the two timestamps, the status, the retry and lease bookkeeping and the
/// dependency lists, none of which the requester authored or the model reads.
/// What it costs is not only the tokens those fields take — it is the cache.
/// Serialization is in key order, and `created_at` sorts ahead of everything the
/// request is made of, so the first byte after `{"blocked_by":[],"blocks":[],` is
/// a timestamp and nothing behind it is ever shared. Measured on two consecutive
/// rounds of one loop, whose request does not move, the rendered halves shared
/// 73 bytes of 708 and the first difference was that timestamp.
///
/// What a requester authored is `input`, and the branches that read it also want
/// the type. Both are the same for every round of one request, which is what
/// makes them cacheable at all.
fn request_half(task: &cog_core::Task) -> serde_json::Value {
    let mut input = task.input.clone();
    if let Some(fields) = input.as_object_mut() {
        // 角色已经把适用原则渲染成 `context.principles`，原始数组不再抄第二份。
        fields.remove(cog_core::INPUT_PRINCIPLES);
        fields.remove(cog_core::INPUT_PLANNER_PRINCIPLES);
        // The Task's first-class fields are the one holder of these values when
        // they are present; an old input copy would send the same bytes twice.
        if !task.design_docs.is_empty() {
            fields.remove("design_docs");
        }
        for (key, value) in [
            ("terminal", &task.terminal),
            ("now", &task.now),
            ("gap", &task.gap),
        ] {
            if !value.is_empty() {
                fields.remove(key);
            }
        }
    }
    let mut request = serde_json::json!({
        "input": input,
        "task_type": &task.task_type,
    });
    // The task layer is the same for every attempt at this task: the three
    // cells and the cited design documents belong there, so a rewrite does not
    // move them into the varying part. Document references are ordered by path
    // so two runs of the same task render identical bytes.
    if !task.terminal.is_empty() {
        request["terminal"] = serde_json::json!(&task.terminal);
    }
    if !task.now.is_empty() {
        request["now"] = serde_json::json!(&task.now);
    }
    if !task.gap.is_empty() {
        request["gap"] = serde_json::json!(&task.gap);
    }
    if !task.design_docs.is_empty() {
        let mut docs = task.design_docs.clone();
        docs.sort_by(|a, b| a.doc_path.cmp(&b.doc_path));
        request["design_docs"] = serde_json::json!(docs);
    }
    request
}

/// Attach the stable half to a document that is not one of task and context.
///
/// Which half a field belongs to is a property of the request, not of how the
/// varying fields happen to be arranged. An actor whose document is a single
/// flat map still has a half that never moves between attempts — its
/// instructions, its answer contract — and a half that does: the goal, the
/// debate so far, this round's branches. Written under
/// [`cog_core::contract::prompt::PROMPT_CONTRACT_KEY`], the runtime renders the
/// stable half first and drops it from the user message, so the varying fields
/// cannot sit in front of it. Left in the map they are serialized in key order,
/// where the field that changes sorts wherever its name happens to fall —
/// `goal` sorts before `instruction`, and the constant sentence never enters the
/// cacheable prefix at all.
pub(crate) fn with_contract(
    mut document: serde_json::Value,
    mut contract: serde_json::Value,
) -> serde_json::Value {
    if let Some(map) = contract.as_object_mut() {
        map.insert(
            "contract_version".to_string(),
            serde_json::json!(cog_core::contract::prompt::L0_CONTRACT_VERSION),
        );
    }
    tracing::debug!(
        contract_version = cog_core::contract::prompt::L0_CONTRACT_VERSION,
        "actor stable contract version"
    );
    if let Some(fields) = document.as_object_mut() {
        fields.insert(
            cog_core::contract::prompt::PROMPT_CONTRACT_KEY.to_string(),
            contract,
        );
    }
    document
}

/// Validate raw actor output against a configured JSON Schema.
///
/// Returns `true` when the output parses as JSON and satisfies the schema.
/// Failures are logged as warnings; callers always keep their legacy
/// lenient parsing so a mis-configured schema can never break the pipeline.
pub(crate) fn validate_against_schema(
    schema: &serde_json::Value,
    output: &str,
    agent_kind: &str,
) -> bool {
    let value: serde_json::Value = match serde_json::from_str(output) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                agent_kind = %agent_kind,
                error = %e,
                "Actor output is not valid JSON; cannot apply configured schema"
            );
            return false;
        }
    };

    let validator = match jsonschema::validator_for(schema) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                agent_kind = %agent_kind,
                error = %e,
                "Configured PGE output schema is invalid; ignoring it"
            );
            return true;
        }
    };

    let errors: Vec<String> = validator
        .iter_errors(&value)
        .map(|e| e.to_string())
        .collect();
    if errors.is_empty() {
        true
    } else {
        tracing::warn!(
            agent_kind = %agent_kind,
            errors = ?errors,
            "Actor output failed configured schema validation"
        );
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{actor_input, validate_against_schema};

    fn task_with_goal(goal: &str) -> cog_core::Task {
        cog_core::Task::new(
            "t-1",
            cog_core::TaskType::Planner,
            serde_json::json!({ "goal": goal }),
        )
    }

    /// 上下文抄了一遍 goal 时，请求那半不再抄第二遍。
    ///
    /// 每一条角色契约都读 `context.goal`，所以删的是 `task.input.goal`：
    /// 契约里指着的那个字段仍在，模型读到的文字一字不少，少付的是重复的那一份。
    #[test]
    fn the_goal_is_in_the_request_once() {
        let goal = "fix the boot phase footprint alert";
        let task = task_with_goal(goal);
        let input = actor_input(
            &task,
            serde_json::json!({ "instructions": "read context.goal" }),
            serde_json::json!({ "goal": goal, "task_id": "t-1" }),
        );

        let rendered = input.to_string();
        let occurrences = rendered.matches(goal).count();
        assert_eq!(
            occurrences, 1,
            "the goal is in the request {occurrences} times: {rendered}"
        );
        assert_eq!(input["context"]["goal"], serde_json::json!(goal));
        assert!(
            input["task"]["input"].get("goal").is_none(),
            "the request half still carries a second copy: {}",
            input["task"]["input"]
        );
        assert_eq!(
            input["task"]["input"]["task_type"],
            serde_json::json!(null),
            "removing the goal must not take anything else with it: {}",
            input["task"]["input"]
        );
    }

    /// 两份 goal 不同时不是重复，是两个值，都得留着。
    #[test]
    fn a_context_goal_that_says_something_else_survives() {
        let task = task_with_goal("the request's goal");
        let input = actor_input(
            &task,
            serde_json::json!({}),
            serde_json::json!({ "goal": "the context's goal" }),
        );

        assert_eq!(
            input["task"]["input"]["goal"],
            serde_json::json!("the request's goal")
        );
        assert_eq!(
            input["context"]["goal"],
            serde_json::json!("the context's goal")
        );
    }

    /// 整份任务输入被抄进上下文时，已经在别处的字段不再抄第二遍。
    ///
    /// 判据是「这段字在这份请求里出现几次」，不是「这个字段叫什么」：字段名
    /// 会随任务的形状变，重复的字节不会。这条用例的题目就是那一件实测任务的
    /// 形状——`goal` 与 `failure_log` 实测各 32 KB，两份就是整个请求的 43%。
    #[test]
    fn a_context_input_copy_does_not_send_what_the_request_already_sends() {
        let goal = "修好 EVENT_BUS 指标没有播种的那条用例";
        let failure_log = "## Test (job 126812962037)\n".repeat(200);
        let mut task = task_with_goal(goal);
        task.input["failure_log"] = serde_json::json!(failure_log);
        task.input["change_id"] = serde_json::json!("change-ledger-1");

        let input = actor_input(
            &task,
            serde_json::json!({}),
            serde_json::json!({
                "goal": goal,
                "input": {
                    "goal": goal,
                    "failure_log": failure_log,
                    "change_id": "change-ledger-1",
                    "only_in_the_context_input": "keep-me",
                },
            }),
        );

        let rendered = input.to_string();
        assert_eq!(
            rendered.matches(goal).count(),
            1,
            "goal 在请求里出现了不止一次"
        );
        assert_eq!(
            rendered.matches("## Test (job 126812962037)").count(),
            200,
            "failure_log 的第二份没有被删掉: {} 份",
            rendered.matches("## Test (job 126812962037)").count() / 200
        );
        // 别处没有的那一份必须原样留着，否则这条规则会删掉模型唯一能读到的值。
        assert_eq!(
            input["context"]["input"]["only_in_the_context_input"],
            serde_json::json!("keep-me"),
            "上下文输入里唯一的那一份被删了: {}",
            input["context"]["input"]
        );
    }

    /// 两份值不同时不是重复：删任何一份都会改变这次请求的意思。
    #[test]
    fn a_context_input_field_that_says_something_else_survives() {
        let mut task = task_with_goal("请求里的目标");
        task.input["failure_log"] = serde_json::json!("请求里的日志");

        let input = actor_input(
            &task,
            serde_json::json!({}),
            serde_json::json!({
                "goal": "请求里的目标",
                "input": { "failure_log": "上下文里另写的日志" },
            }),
        );

        assert_eq!(
            input["context"]["input"]["failure_log"],
            serde_json::json!("上下文里另写的日志")
        );
        assert_eq!(
            input["task"]["input"]["failure_log"],
            serde_json::json!("请求里的日志")
        );
    }

    /// 上下文里没有 goal 时，请求那半是唯一的一份，动不得。
    #[test]
    fn a_goal_with_nothing_to_compare_against_is_kept() {
        let task = task_with_goal("the only copy");
        let input = actor_input(&task, serde_json::json!({}), serde_json::json!({}));

        assert_eq!(
            input["task"]["input"]["goal"],
            serde_json::json!("the only copy")
        );
    }

    /// A stage name this one test owns, for reading a counter the production
    /// paths also write.
    ///
    /// The self-review counters live on the process-global observable, and every
    /// test in this binary runs in that one process, so a difference read of a
    /// cell a production path also writes is a read of a counter other tests may
    /// be moving at the same moment: reading `{stage="moderator",
    /// reason="disabled"}` against its own earlier value once landed five ahead
    /// of what the call under test had left there. The role and the case both go
    /// into the name, so no two tests write the same cell; a name no production
    /// path passes also proves the stage that was recorded came from the
    /// argument rather than from a constant somewhere.
    fn planner_schema() -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "required": ["summary", "sub_tasks"],
            "properties": {
                "summary": { "type": "string" },
                "plan": { "type": "object" },
                "sub_tasks": { "type": "array" }
            }
        })
    }

    #[test]
    fn schema_validation_accepts_conforming_output() {
        let output = r#"{"summary": "do the thing", "plan": {}, "sub_tasks": []}"#;
        assert!(validate_against_schema(
            &planner_schema(),
            output,
            "planner"
        ));
    }

    #[test]
    fn schema_validation_rejects_missing_required_fields() {
        let output = r#"{"plan": {}}"#;
        assert!(!validate_against_schema(
            &planner_schema(),
            output,
            "planner"
        ));
    }

    #[test]
    fn schema_validation_rejects_non_json_output() {
        assert!(!validate_against_schema(
            &planner_schema(),
            "not json at all",
            "planner"
        ));
    }

    #[test]
    fn invalid_schema_is_ignored_not_fatal() {
        let bad_schema = serde_json::json!({"type": "nonsense-type"});
        assert!(validate_against_schema(
            &bad_schema,
            r#"{"a": 1}"#,
            "planner"
        ));
    }
}
