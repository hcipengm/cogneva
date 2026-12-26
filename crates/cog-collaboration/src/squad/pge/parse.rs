//! Parser helpers shared by planner, generator and evaluator roles, and the
//! legacy response shapes they still accept.

use crate::squad::pge::types::{
    Artifact, Criterion, EvaluationResult, GeneratorOutput, PlannerOutput, Verdict,
};
use tracing::info;

pub fn parse_planner_output(value: &serde_json::Value, goal: &str) -> PlannerOutput {
    // Same guard as the generator: an empty plan is a valid plan, so a spent
    // iteration budget that is not named here travels downstream as a planner
    // that looked at the goal and found nothing to do.
    if let Some(reason) = crate::squad::pge::types::iteration_budget_exhausted_reason(value)
        .or_else(|| crate::squad::pge::types::context_floor_reason(value))
        .or_else(|| crate::squad::pge::types::no_checkout_progress_reason(value))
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
    serde_json::from_value(value.clone()).unwrap_or_else(|_| PlannerOutput {
        definition: None,
        summary: format!("Plan for: {}", goal),
        plan: value.clone(),
        sub_tasks: Vec::new(),
        acceptance_criteria: Vec::new(),
        targets: Vec::new(),
        items: Vec::new(),
        design_doc_draft: None,
    })
}

pub fn parse_generator_output(value: &serde_json::Value) -> GeneratorOutput {
    repair_change_artifacts(parse_generator_output_as_written(value))
}

/// Read the generator's result exactly as it was written.
fn parse_generator_output_as_written(value: &serde_json::Value) -> GeneratorOutput {
    // A spent iteration budget is checked before the shape parses: the sentinel
    // is a valid JSON object that simply has none of this role's fields, so
    // every later branch would read it as a generator that returned nothing.
    if let Some(reason) = crate::squad::pge::types::iteration_budget_exhausted_reason(value)
        .or_else(|| crate::squad::pge::types::context_floor_reason(value))
        .or_else(|| crate::squad::pge::types::no_checkout_progress_reason(value))
    {
        return GeneratorOutput {
            content: serde_json::Value::String(reason),
            artifacts: Vec::new(),
        };
    }
    serde_json::from_value(value.clone()).unwrap_or_else(|_| {
        if let Some(artifact) = try_extract_change_artifact(value) {
            return GeneratorOutput {
                content: serde_json::Value::Null,
                artifacts: vec![artifact],
            };
        }
        GeneratorOutput {
            content: value.clone(),
            artifacts: Vec::new(),
        }
    })
}

/// Repair the structure of every change artifact from its body.
///
/// The body is the part of a diff that carries the change; the `@@` counts are
/// arithmetic over it and the final newline is punctuation the parser requires.
/// A generator that writes the right body under a wrong count, or closes it
/// without a terminating newline, produces a diff that only the apply gate can
/// reject, and it rejects it with a line number — a verdict the generator
/// cannot act on, so the same mistake recurs on every retry. Repairing here, at
/// the one place model output becomes an artifact, costs no tokens and changes
/// nothing about what the diff says; whether the body applies to the file at the
/// declared start line remains the apply/compile gate's call.
///
/// Only change artifacts are touched: an artifact that merely contains `@@`
/// lines is not a diff and must survive verbatim.
fn repair_change_artifacts(mut output: GeneratorOutput) -> GeneratorOutput {
    for artifact in &mut output.artifacts {
        if !artifact.is_change() {
            continue;
        }
        let defect = cog_core::diff_structural_defect(&artifact.content);
        if let Some(repaired) = cog_core::normalize_diff_hunk_headers(&artifact.content) {
            info!(
                artifact = %artifact.name,
                defect = ?defect,
                "repaired diff structure from the body"
            );
            artifact.content = repaired;
        }
    }
    output
}

/// Best-effort extraction of a change artifact from a raw fallback result.
/// The reasoning-only model sometimes returns XML-wrapped, markdown-fenced,
/// or free-text unified diffs instead of strict JSON; this lets the downstream
/// pipeline still find the change when `build_result` falls back to
/// `{ "result": thought }`.
fn try_extract_change_artifact(value: &serde_json::Value) -> Option<Artifact> {
    let text = value.get("result").and_then(|v| v.as_str())?;

    // Try several diff markers in order of preference.
    let markers = ["diff --git", "```diff", "```change", "--- a/", "--- a\\"];
    let mut start = None;
    for marker in &markers {
        if let Some(pos) = text.find(marker) {
            start = Some(pos);
            break;
        }
    }
    let start = start?;

    // Find the end: prefer the nearest closing markdown fence or XML tag.
    let rest = &text[start..];
    let fence_end = rest.find("\n```").unwrap_or(rest.len());
    let xml_end = rest.find("</artifact>").unwrap_or(rest.len());
    let end = fence_end.min(xml_end);
    let mut content = rest[..end].trim().to_string();

    // Strip leading markdown fence marker if present.
    if content.starts_with("```diff") || content.starts_with("```change") {
        content = content
            .trim_start_matches("```diff")
            .trim_start_matches("```change")
            .trim_start()
            .to_string();
    }

    // Ensure the content starts with a unified-diff marker.
    if !content.starts_with("diff --git")
        && !content.starts_with("--- a/")
        && !content.starts_with("--- a\\")
    {
        return None;
    }

    if content.is_empty() {
        return None;
    }

    Some(Artifact {
        name: "changes.diff".into(),
        content,
        artifact_type: "change".into(),
    })
}

pub fn parse_evaluation_result(value: &serde_json::Value) -> EvaluationResult {
    let passed = value.get("passed").and_then(|v| v.as_bool());
    let score = value
        .get("score")
        .and_then(|v| v.as_u64())
        .map(|s| s as u32);

    let mut result: EvaluationResult = serde_json::from_value(value.clone()).unwrap_or_else(|_| {
        let verdict = match passed {
            Some(true) => Verdict::Pass,
            Some(false) => {
                if score.unwrap_or(0) >= 60 {
                    Verdict::Partial
                } else {
                    Verdict::Fail
                }
            }
            None => match score {
                Some(s) if s >= 80 => Verdict::Pass,
                Some(s) if s >= 60 => Verdict::Partial,
                Some(_) => Verdict::Fail,
                None => Verdict::Fail,
            },
        };
        let criteria: Vec<Criterion> = value
            .get("criteria")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        EvaluationResult {
            verdict,
            feedback: value
                .get("feedback")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            score,
            criteria,
            details: Some(value.clone()),
        }
    });

    // Backward compat: if the input has a legacy `passed` field, re-derive
    // verdict so callers that only supply `passed`+`score` get the correct
    // semantic verdict even though `verdict` has a serde default.
    if passed.is_some() || (score.is_some() && result.verdict == Verdict::Fail) {
        result.verdict = match passed {
            Some(true) => Verdict::Pass,
            Some(false) => {
                if score.unwrap_or(0) >= 60 {
                    Verdict::Partial
                } else {
                    Verdict::Fail
                }
            }
            None => match score {
                Some(s) if s >= 80 => Verdict::Pass,
                Some(s) if s >= 60 => Verdict::Partial,
                Some(_) => Verdict::Fail,
                None => Verdict::Fail,
            },
        };
    }

    result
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
}
