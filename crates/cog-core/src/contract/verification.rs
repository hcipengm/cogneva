//! Generic task acceptance contract.
//!
//! A task that carries a directly checkable acceptance criterion names its
//! mode in `input.verification`. External facts are verified by implementations
//! published as a [`TaskVerificationRegistry`]; command acceptance is executed
//! by the collaboration executor through its sandbox backend. The core crate
//! owns only the vocabulary and the boundary, never the domain rules.

use crate::{BodyRef, SFResult, Task};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskVerificationState {
    Passed,
    Waiting,
    Failed,
}

/// One lossless piece of evidence read while deciding acceptance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskVerificationEvidence {
    pub source: String,
    pub body: BodyRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskVerificationVerdict {
    pub state: TaskVerificationState,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<TaskVerificationEvidence>,
    #[serde(default)]
    pub facts: serde_json::Value,
}

impl TaskVerificationVerdict {
    pub fn passed(reason: impl Into<String>) -> Self {
        Self {
            state: TaskVerificationState::Passed,
            reason: reason.into(),
            evidence: Vec::new(),
            facts: serde_json::Value::Null,
        }
    }

    pub fn waiting(reason: impl Into<String>) -> Self {
        Self {
            state: TaskVerificationState::Waiting,
            reason: reason.into(),
            evidence: Vec::new(),
            facts: serde_json::Value::Null,
        }
    }

    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            state: TaskVerificationState::Failed,
            reason: reason.into(),
            evidence: Vec::new(),
            facts: serde_json::Value::Null,
        }
    }
}

/// Verifies an external acceptance criterion named by a task.
///
/// Implementations must return `Err` when the fact cannot be read. A read
/// failure is not a verdict: collapsing it into `Passed` or `Failed` would
/// either close work nobody checked or blame the change for an outage.
#[async_trait]
pub trait TaskVerificationRegistry: Send + Sync {
    async fn verify(&self, task: &Task) -> SFResult<TaskVerificationVerdict>;
}
