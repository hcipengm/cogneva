//! From a landing to the changes it delivered: the task row is the only edge.
//!
//! A landing commit names the task it worked under, and the task row names the
//! changes it carried. Nothing derives a task id from the change it works on,
//! so this is the whole join -- and it is a join over task rows, which is why
//! it lives here and not with the account that asks the question.

use std::collections::HashMap;

use cog_core::{ChangeIdentity, Task};

/// The changes a task row says it carried.
///
/// The list, not the first entry: a task that works a whole batch names every
/// row in it, and a reader that took the first would close the task while the
/// rest of the batch is still owed. The single word is read only when the list
/// is absent, for task rows written before the list existed.
pub(crate) fn changes_of_task(task: &Task) -> Vec<ChangeIdentity> {
    let read = |value: &serde_json::Value| -> Option<ChangeIdentity> {
        Some(ChangeIdentity::new(
            value.get("kind")?.as_str()?,
            value.get("scope")?.as_str()?,
            value.get("literal")?.as_str()?,
        ))
    };
    let mut identities: Vec<ChangeIdentity> = task
        .input
        .get(cog_core::INPUT_CHANGE_IDENTITIES)
        .and_then(|list| list.as_array())
        .map(|list| list.iter().filter_map(read).collect())
        .unwrap_or_default();
    if identities.is_empty() {
        if let Some(identity) = task
            .input
            .get(cog_core::INPUT_CHANGE_IDENTITY)
            .and_then(read)
        {
            identities.push(identity);
        }
    }
    identities
}

/// Which landing delivered each change, read off the task rows.
///
/// `landings` maps a task id to the revision its landing commit names. A change
/// worked more than once keeps the delivery of the highest task id -- the ids
/// are ordered, so the newest hand-over is the one whose landing is the answer.
pub fn landed_by_change(
    tasks: &[Task],
    landings: &HashMap<String, String>,
) -> HashMap<ChangeIdentity, String> {
    let mut best: HashMap<ChangeIdentity, (&str, &str)> = HashMap::new();
    for task in tasks {
        let Some(rev) = landings.get(&task.id) else {
            continue;
        };
        for identity in changes_of_task(task) {
            let newer = match best.get(&identity) {
                Some((id, _)) => task.id.as_str() > *id,
                None => true,
            };
            if newer {
                best.insert(identity, (task.id.as_str(), rev.as_str()));
            }
        }
    }
    best.into_iter()
        .map(|(identity, (_, rev))| (identity, rev.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::TaskType;

    fn task(id: &str, identities: &[ChangeIdentity]) -> Task {
        let list: Vec<serde_json::Value> = identities
            .iter()
            .map(|identity| {
                serde_json::json!({
                    "kind": identity.kind,
                    "scope": identity.scope,
                    "literal": identity.literal,
                })
            })
            .collect();
        Task::new(
            id,
            TaskType::Custom("generate-change".into()),
            serde_json::json!({
                cog_core::INPUT_CHANGE_IDENTITY: list[0].clone(),
                cog_core::INPUT_CHANGE_IDENTITIES: list,
            }),
        )
    }

    fn identity(literal: &str) -> ChangeIdentity {
        ChangeIdentity::new("grep", "crates/x", literal)
    }

    #[test]
    fn the_task_row_names_the_delivery_not_the_identity() {
        let change = identity("fn thing");
        let tasks = [task("task-a", std::slice::from_ref(&change))];
        let landings = HashMap::from([("task-a".to_string(), "ccccc".to_string())]);
        assert_eq!(
            landed_by_change(&tasks, &landings).get(&change),
            Some(&"ccccc".to_string()),
            "the landing names the task id, and the task row names the change"
        );
    }

    #[test]
    fn another_tasks_delivery_does_not_name_this_row() {
        let change = identity("fn thing");
        let other = identity("fn other");
        let tasks = [task("task-b", std::slice::from_ref(&other))];
        let landings = HashMap::from([("task-b".to_string(), "ddddd".to_string())]);
        assert_eq!(landed_by_change(&tasks, &landings).get(&change), None);
    }

    #[test]
    fn every_row_behind_the_anchor_reads_as_delivered_by_the_batchs_commit() {
        let anchor = identity("fn anchor");
        let behind = identity("fn other");
        let tasks = [task("task-batch", &[anchor.clone(), behind.clone()])];
        let landings = HashMap::from([("task-batch".to_string(), "eeeee".to_string())]);
        let landed = landed_by_change(&tasks, &landings);
        assert_eq!(landed.get(&anchor), Some(&"eeeee".to_string()));
        assert_eq!(
            landed.get(&behind),
            Some(&"eeeee".to_string()),
            "the commit names the task the batch was worked under, and the row behind the \
             anchor was carried by that same task"
        );
        assert!(
            landed_by_change(&tasks, &HashMap::new()).is_empty(),
            "with no landings nothing is delivered"
        );
    }

    #[test]
    fn the_newest_handover_wins() {
        let change = identity("fn thing");
        let tasks = [
            task("task-a", std::slice::from_ref(&change)),
            task("task-b", std::slice::from_ref(&change)),
        ];
        let landings = HashMap::from([
            ("task-a".to_string(), "aaaaa".to_string()),
            ("task-b".to_string(), "bbbbb".to_string()),
        ]);
        assert_eq!(
            landed_by_change(&tasks, &landings).get(&change),
            Some(&"bbbbb".to_string())
        );
    }
}
