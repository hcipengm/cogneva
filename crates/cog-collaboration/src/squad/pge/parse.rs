//! Parser helpers shared by planner, generator and evaluator roles.

use crate::squad::pge::types::{EvaluationResult, GeneratorOutput, PlannerOutput, Verdict};

pub fn parse_planner_output(value: &serde_json::Value, goal: &str) -> PlannerOutput {
    // Same guard as the generator: an empty plan is a valid plan, so a spent
    // iteration budget that is not named here travels downstream as a planner
    // that looked at the goal and found nothing to do.
    if let Some(reason) = crate::squad::pge::types::iteration_budget_exhausted_reason(value)
        .or_else(|| crate::squad::pge::types::context_floor_reason(value))
    {
        return PlannerOutput {
            definition: None,
            summary: format!("Plan for: {goal}"),
            plan: serde_json::Value::String(reason),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: Vec::new(),
            design_doc_draft: None,
        };
    }
    let mut output = serde_json::from_value(value.clone()).unwrap_or_else(|_| PlannerOutput {
        definition: None,
        summary: format!("Plan for: {}", goal),
        plan: value.clone(),
        sub_tasks: Vec::new(),
        acceptance_criteria: Vec::new(),
        targets: Vec::new(),
        items: Vec::new(),
        design_doc_draft: None,
    });
    // The contract lists `design_doc_draft` as an object so a draft can ride
    // the same call; a planner that is not writing a document still emits the
    // object with every field blank. That is the absence of a draft, not a
    // malformed writeback proposal.
    if output
        .design_doc_draft
        .as_ref()
        .is_some_and(|draft| draft.doc_path.trim().is_empty() && draft.content.trim().is_empty())
    {
        output.design_doc_draft = None;
    }
    output
}

pub fn parse_generator_output(value: &serde_json::Value) -> GeneratorOutput {
    if let Some(reason) = crate::squad::pge::types::iteration_budget_exhausted_reason(value)
        .or_else(|| crate::squad::pge::types::context_floor_reason(value))
    {
        return GeneratorOutput {
            content: serde_json::Value::String(reason),
        };
    }
    // 唯一输出载体：模型答案里的 `content` 字段；没有这个字段时整份答案就是
    // content（自由文本答案仍落到同一个载体上，不另开第二种格式）。
    let content = value
        .get("content")
        .cloned()
        .unwrap_or_else(|| value.clone());
    let content = match content {
        serde_json::Value::String(text) => {
            let repaired =
                if text.contains("diff --git") || !cog_core::parse_diff_targets(&text).is_empty() {
                    cog_core::normalize_diff_hunk_headers(&text).unwrap_or(text)
                } else {
                    text
                };
            serde_json::Value::String(repaired)
        }
        other => other,
    };
    GeneratorOutput { content }
}

pub fn parse_evaluation_result(value: &serde_json::Value) -> EvaluationResult {
    serde_json::from_value::<EvaluationResult>(value.clone()).unwrap_or_else(|_| {
        let feedback = value
            .get("feedback")
            .and_then(|v| v.as_str())
            .or_else(|| value.as_str())
            .unwrap_or("")
            .to_string();
        EvaluationResult {
            verdict: Verdict::Fail,
            feedback,
            score: value
                .get("score")
                .and_then(|v| v.as_u64())
                .map(|s| s as u32),
            criteria: value
                .get("criteria")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            details: Some(value.clone()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_that_names_only_items_keeps_its_cells() {
        let value = serde_json::json!({
            "summary": "read the cluster",
            "items": [{
                "id": "report",
                "terminal": "the report is committed",
                "now": "no report exists",
                "gap": "write the report",
                "state": "未落"
            }]
        });
        let output = parse_planner_output(&value, "verify the deployment");
        assert_eq!(output.items.len(), 1);
        assert_eq!(output.items[0].id, "report");
        assert!(output.plan.is_object());
    }

    #[test]
    fn an_all_blank_design_doc_draft_is_no_draft() {
        let value = serde_json::json!({
            "summary": "read the cluster",
            "items": [{
                "id": "report",
                "terminal": "the report is committed",
                "now": "no report exists",
                "gap": "write the report"
            }],
            "design_doc_draft": {
                "doc_path": "",
                "content": "",
                "base_rev": "",
                "base_sha256": ""
            }
        });
        let output = parse_planner_output(&value, "verify the deployment");
        assert!(
            output.design_doc_draft.is_none(),
            "a planner that writes no document must not trigger a design-doc writeback"
        );
    }
}
