//! Dependency edges over a fixed batch of tasks.
//!
//! Explicit edges, deterministic structural edges and model-inferred semantic
//! edges are combined here. A model may only name pairs of existing task ids;
//! it can never add, remove or rewrite a task. Unknown ids, self edges,
//! duplicate edges and cycles are refused.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use cog_core::Task;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DependencySource {
    Explicit,
    Structural,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyEdge {
    pub before: String,
    pub after: String,
    pub reason: String,
    pub source: DependencySource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyError {
    UnknownTask(String),
    SelfEdge(String),
    Duplicate(String, String),
    Cycle(Vec<String>),
}

impl std::fmt::Display for DependencyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTask(id) => write!(f, "dependency edge names unknown task {id}"),
            Self::SelfEdge(id) => write!(f, "task {id} depends on itself"),
            Self::Duplicate(before, after) => {
                write!(f, "duplicate dependency edge {before} -> {after}")
            }
            Self::Cycle(ids) => write!(f, "dependency cycle: {}", ids.join(" -> ")),
        }
    }
}

impl std::error::Error for DependencyError {}

/// Edges derivable from the task payloads without a model:
/// producer/consumer paths, write/write conflicts and shared exclusive
/// resources. Conflicts between two unordered writers are ordered by stable
/// task id so the result is deterministic.
pub fn structural_dependency_edges(tasks: &[Task]) -> Vec<DependencyEdge> {
    let mut producers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut writers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut exclusive: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for task in tasks {
        for path in string_list(task.input.get("produces")) {
            producers.entry(path).or_default().push(task.id.clone());
        }
        for path in string_list(task.input.get("writes")) {
            writers.entry(path).or_default().push(task.id.clone());
        }
        for resource in string_list(task.input.get("exclusive_resources")) {
            exclusive.entry(resource).or_default().push(task.id.clone());
        }
    }
    let mut edges = Vec::new();
    for task in tasks {
        for path in string_list(task.input.get("consumes")) {
            if let Some(sources) = producers.get(&path) {
                for producer in sources {
                    if producer != &task.id {
                        edges.push(edge(
                            producer,
                            &task.id,
                            &format!("produces {path}"),
                            DependencySource::Structural,
                        ));
                    }
                }
            }
        }
        for path in string_list(task.input.get("reads")) {
            if let Some(sources) = writers.get(&path) {
                for writer in sources {
                    if writer != &task.id {
                        edges.push(edge(
                            writer,
                            &task.id,
                            &format!("writes {path}"),
                            DependencySource::Structural,
                        ));
                    }
                }
            }
        }
    }
    for (path, ids) in &writers {
        let mut ordered = ids.clone();
        ordered.sort();
        ordered.dedup();
        for pair in ordered.windows(2) {
            edges.push(edge(
                &pair[0],
                &pair[1],
                &format!("serialized write of {path}"),
                DependencySource::Structural,
            ));
        }
    }
    for (resource, ids) in &exclusive {
        let mut ordered = ids.clone();
        ordered.sort();
        ordered.dedup();
        for pair in ordered.windows(2) {
            edges.push(edge(
                &pair[0],
                &pair[1],
                &format!("exclusive resource {resource}"),
                DependencySource::Structural,
            ));
        }
    }
    edges.sort_by(|a, b| {
        (a.before.clone(), a.after.clone(), a.source).cmp(&(
            b.before.clone(),
            b.after.clone(),
            b.source,
        ))
    });
    edges.dedup_by(|a, b| a.before == b.before && a.after == b.after);
    edges
}

fn edge(before: &str, after: &str, reason: &str, source: DependencySource) -> DependencyEdge {
    DependencyEdge {
        before: before.to_string(),
        after: after.to_string(),
        reason: reason.to_string(),
        source,
    }
}

fn string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::trim))
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Combine explicit edges, structural edges and model-proposed semantic edges
/// over the same fixed task batch. Model edges are checked for unknown ids,
/// self edges, duplicates and cycles exactly like explicit ones; a refused
/// model answer never silently removes tasks or runs the batch unordered.
pub fn analyze_dependencies(
    tasks: &[Task],
    explicit: &[DependencyEdge],
    model_edges: &[DependencyEdge],
) -> Result<Vec<DependencyEdge>, DependencyError> {
    let mut combined = Vec::new();
    combined.extend(explicit.iter().cloned().map(|mut e| {
        e.source = DependencySource::Explicit;
        e
    }));
    combined.extend(structural_dependency_edges(tasks));
    combined.extend(model_edges.iter().cloned().map(|mut e| {
        e.source = DependencySource::Model;
        e
    }));
    validate_dependency_edges(tasks, &combined)
}

pub fn validate_dependency_edges(
    tasks: &[Task],
    edges: &[DependencyEdge],
) -> Result<Vec<DependencyEdge>, DependencyError> {
    let ids: BTreeSet<&str> = tasks.iter().map(|task| task.id.as_str()).collect();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut deduped: Vec<DependencyEdge> = Vec::new();
    for edge in edges {
        if !ids.contains(edge.before.as_str()) {
            return Err(DependencyError::UnknownTask(edge.before.clone()));
        }
        if !ids.contains(edge.after.as_str()) {
            return Err(DependencyError::UnknownTask(edge.after.clone()));
        }
        if edge.before == edge.after {
            return Err(DependencyError::SelfEdge(edge.before.clone()));
        }
        if !seen.insert((edge.before.clone(), edge.after.clone())) {
            return Err(DependencyError::Duplicate(
                edge.before.clone(),
                edge.after.clone(),
            ));
        }
        deduped.push(edge.clone());
    }
    detect_cycle(&ids, &deduped)?;
    deduped.sort_by(|a, b| {
        (a.before.clone(), a.after.clone()).cmp(&(b.before.clone(), b.after.clone()))
    });
    Ok(deduped)
}

fn detect_cycle(ids: &BTreeSet<&str>, edges: &[DependencyEdge]) -> Result<(), DependencyError> {
    let mut indegree: BTreeMap<&str, usize> = ids.iter().map(|id| (*id, 0)).collect();
    let mut outgoing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in edges {
        *indegree.entry(edge.after.as_str()).or_default() += 1;
        outgoing
            .entry(edge.before.as_str())
            .or_default()
            .push(edge.after.as_str());
    }
    let mut queue: VecDeque<&str> = indegree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut visited = 0usize;
    while let Some(id) = queue.pop_front() {
        visited += 1;
        if let Some(nexts) = outgoing.get(id) {
            for next in nexts {
                if let Some(degree) = indegree.get_mut(*next) {
                    *degree = degree.saturating_sub(1);
                    if *degree == 0 {
                        queue.push_back(next);
                    }
                }
            }
        }
    }
    if visited == ids.len() {
        Ok(())
    } else {
        let remaining: Vec<String> = indegree
            .into_iter()
            .filter(|(_, degree)| *degree > 0)
            .map(|(id, _)| id.to_string())
            .collect();
        Err(DependencyError::Cycle(remaining))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{Task, TaskType};

    fn task(id: &str, input: serde_json::Value) -> Task {
        Task::new(id, TaskType::Custom("unit_work".into()), input)
    }

    #[test]
    fn model_edges_only_name_existing_tasks_and_reject_cycles_and_duplicates() {
        let tasks = vec![
            task("t1", serde_json::json!({})),
            task("t2", serde_json::json!({})),
        ];
        let ok = vec![DependencyEdge {
            before: "t1".into(),
            after: "t2".into(),
            reason: "t2 consumes t1 output".into(),
            source: DependencySource::Model,
        }];
        assert_eq!(validate_dependency_edges(&tasks, &ok).unwrap().len(), 1);

        let unknown = vec![DependencyEdge {
            before: "t1".into(),
            after: "t9".into(),
            reason: "x".into(),
            source: DependencySource::Model,
        }];
        assert_eq!(
            validate_dependency_edges(&tasks, &unknown),
            Err(DependencyError::UnknownTask("t9".into()))
        );

        let cycle = vec![
            DependencyEdge {
                before: "t1".into(),
                after: "t2".into(),
                reason: "x".into(),
                source: DependencySource::Model,
            },
            DependencyEdge {
                before: "t2".into(),
                after: "t1".into(),
                reason: "x".into(),
                source: DependencySource::Model,
            },
        ];
        assert!(matches!(
            validate_dependency_edges(&tasks, &cycle),
            Err(DependencyError::Cycle(_))
        ));
    }

    #[test]
    fn structural_edges_cover_producer_consumers_and_write_conflicts() {
        let tasks = vec![
            task(
                "t1",
                serde_json::json!({"writes": ["config/a.json"], "produces": ["build/out"]}),
            ),
            task("t2", serde_json::json!({"writes": ["config/a.json"]})),
            task(
                "t3",
                serde_json::json!({"consumes": ["build/out"], "exclusive_resources": ["gpu"]}),
            ),
            task("t4", serde_json::json!({"exclusive_resources": ["gpu"]})),
        ];
        let edges = structural_dependency_edges(&tasks);
        assert!(edges.iter().any(|e| e.before == "t1" && e.after == "t2"));
        assert!(edges.iter().any(|e| e.before == "t1" && e.after == "t3"));
        assert!(edges.iter().any(|e| e.before == "t3" && e.after == "t4"));
    }

    #[test]
    fn model_edges_merge_with_explicit_and_structural_edges() {
        let tasks = vec![
            task("t1", serde_json::json!({"produces": ["art"]})),
            task("t2", serde_json::json!({"consumes": ["art"]})),
            task("t3", serde_json::json!({})),
        ];
        let explicit = vec![DependencyEdge {
            before: "t2".into(),
            after: "t3".into(),
            reason: "given".into(),
            source: DependencySource::Explicit,
        }];
        let model = vec![DependencyEdge {
            before: "t1".into(),
            after: "t3".into(),
            reason: "semantic".into(),
            source: DependencySource::Model,
        }];
        let merged = analyze_dependencies(&tasks, &explicit, &model).unwrap();
        assert_eq!(merged.len(), 3);
        // No model answer: explicit + structural edges still survive.
        let fallback = analyze_dependencies(&tasks, &explicit, &[]).unwrap();
        assert_eq!(fallback.len(), 2);
    }
}
