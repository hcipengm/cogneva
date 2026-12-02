//! 员工与轮次事实的载荷。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 一个人离场（`employee_retired` 的载荷）。`agent_id` 是信封字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeeRetiredFact {
    #[serde(skip)]
    pub at: DateTime<Utc>,
    #[serde(skip)]
    pub agent_id: String,
}

/// 一个员工注册上来（`employee` 的 `registered` 载荷）。`agent_id` 是信封字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeeRegisteredFact {
    pub role: String,
    /// 工号；第一次注册时给出。发号不再是另一条事实，它是注册这一格的同一次发生。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    #[serde(skip)]
    pub workspace_id: String,
    pub hostname: String,
    #[serde(skip)]
    pub agent_id: String,
}

/// 一轮收工（`round_closed` 的载荷）。`round` 与 `actor` 是信封字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundClosedFact {
    pub status: String,
    pub elapsed_ms: Option<u64>,
    #[serde(skip)]
    pub round: String,
    #[serde(skip)]
    pub actor: String,
}
