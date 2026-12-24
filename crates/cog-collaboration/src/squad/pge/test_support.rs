//! Shared fixtures for the pipeline and roundtable test modules.
//!
//! A mock that answers every question with one canned value is judged as
//! "nobody answered this item": completion judging reads `verdicts`. Both
//! modules used to carry their own copy of this adapter and the copies had
//! already drifted (one gained the own-cause pass-through first), so it lives
//! here once.

/// Answer the question the fixture was asked, from the scripted response.
///
/// A response that names a cause of its own (a spent budget, an upstream
/// failure) is handed back verbatim: the synthesis below only stands in for
/// "this role judged", and rewriting a failed call into a verdict hides the
/// failure from the terminal guards.
pub(crate) fn as_completion_answer(
    input: &serde_json::Value,
    response: serde_json::Value,
) -> serde_json::Value {
    if let Some(answer) = crate::squad::pge::types::answer_names_its_own_cause(&response) {
        return answer;
    }
    if response.get("verdicts").is_some() {
        return response;
    }
    let asks = input
        .get("contract")
        .and_then(|contract| contract.get("instructions"))
        .or_else(|| input.get("instructions"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.contains("Judge whether each terminal description is true"));
    if !asks {
        return response;
    }
    let ok = response
        .get("verdict")
        .and_then(|v| v.as_str())
        .map(|v| v.eq_ignore_ascii_case("pass"))
        .unwrap_or(true);
    let reason = response
        .get("feedback")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let verdicts: Vec<serde_json::Value> = input
        .get("items")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.get("id"))
                .map(|id| serde_json::json!({"id": id, "ok": ok, "reason": reason}))
                .collect()
        })
        .unwrap_or_default();
    serde_json::json!({ "verdicts": verdicts })
}
