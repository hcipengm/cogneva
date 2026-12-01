//! 花销事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmSkipFact {
    pub stage: String,
    pub reason: String,
    #[serde(skip)]
    pub at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendVerdictFact {
    pub window_start: String,
    pub window_end: String,
    pub verdict: String,
    pub skip_reason: String,
    pub skips: i64,
    pub calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    #[serde(skip)]
    pub actor: String,
}
