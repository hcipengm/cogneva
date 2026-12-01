//! 构建计划事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildPlannedFact {
    pub rerun: Vec<String>,
    pub reused: usize,
    pub changed: usize,
    pub source: String,
}
