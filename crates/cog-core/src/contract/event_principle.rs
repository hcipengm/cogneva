//! 原则判决事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipleJudgedFact {
    pub state: Option<String>,
    pub platform_gate: Option<String>,
    pub measured_rev: Option<String>,
    #[serde(skip)]
    pub slug: String,
}
