//! 员工与轮次事实的载荷。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 工号发出去（`employee_number_allocated` 的载荷）。`agent_id` 是信封字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeeAllocatedFact {
    pub person: String,
    pub number: u32,
    #[serde(skip)]
    pub agent_id: String,
}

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
