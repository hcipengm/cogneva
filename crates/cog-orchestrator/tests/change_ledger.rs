//! Acceptance for a landing committed through the `chg-` identity channel:
//! the trailer joins the task row to the change identity, so the ledger can
//! stamp the delivered revision.

use std::collections::HashMap;

use cog_core::{ChangeIdentity, Task, TaskType};
use cog_orchestrator::change_ledger::landing_trailers;
use cog_orchestrator::task_landing::landed_by_change;

#[test]
fn a_landing_with_a_chg_identity_stamps_its_delivered_rev() {
    let identity = ChangeIdentity::new("grep", "crates/example", "fn thing");
    let encoded = serde_json::json!({
        "kind": identity.kind,
        "scope": identity.scope,
        "literal": identity.literal,
    });
    let task = Task::new(
        "task-chg-1",
        TaskType::Custom("generate-change".into()),
        serde_json::json!({
            cog_core::INPUT_CHANGE_IDENTITY: encoded.clone(),
            cog_core::INPUT_CHANGE_IDENTITIES: vec![encoded],
        }),
    );
    let log = "rev-0123456789\u{1f}fix(x): landed through the channel\n\n\
               Landing change task-chg-1\n\
               Change-Id: chg-42\n\
               \u{1e}";
    let landings: HashMap<String, String> = landing_trailers(log);
    assert_eq!(
        landings.get("task-chg-1").map(String::as_str),
        Some("rev-0123456789"),
        "the landing trailer names the task row the ledger joins through"
    );
    assert_eq!(
        landed_by_change(&[task], &landings)
            .get(&identity)
            .map(String::as_str),
        Some("rev-0123456789"),
        "the chg- landing must resolve to the change identity it carried"
    );
}
