//! 变更事实的载荷。

use serde::{Deserialize, Serialize};

/// 候选被量了一次（`change_measured` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeMeasuredFact {
    pub status: String,
    pub note: String,
    #[serde(skip)]
    pub artifact_id: String,
    #[serde(skip)]
    pub actor: String,
    #[serde(skip)]
    pub scope: String,
}

/// 候选被接受（`change_accepted` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeAcceptedFact {
    pub reason: String,
    #[serde(skip)]
    pub artifact_id: String,
    #[serde(skip)]
    pub actor: String,
    #[serde(skip)]
    pub scope: String,
}

/// 候选被拒绝（`change_rejected` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRejectedFact {
    pub reason: String,
    #[serde(skip)]
    pub artifact_id: String,
    #[serde(skip)]
    pub actor: String,
    #[serde(skip)]
    pub scope: String,
}

/// 一次测量：这条变更对着树量出来是什么状态（`change_judged` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeJudgedFact {
    pub kind: String,
    pub scope: String,
    pub literal: String,
    pub state: String,
    pub measured_rev: Option<String>,
    pub retire_reason: Option<String>,
    pub unsettled_reason: Option<String>,
    pub parent_observation: Option<String>,
}

/// 一次 reading：一行变更账的 title／assertion 从哪来（`change_declared` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeDeclaredFact {
    pub kind: String,
    pub scope: String,
    pub literal: String,
    pub title: Option<String>,
    pub assertion: Option<String>,
    pub doc: String,
    pub verdict: Option<String>,
    pub priority: String,
    pub block: String,
    pub first_seen_rev: Option<String>,
}

/// 一次落地走到哪（`change_landed` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeLandedFact {
    pub change_id: String,
    pub base: String,
    pub landed_rev: String,
    pub state: String,
    pub retired_reason: Option<String>,
    pub record: Option<String>,
    pub closed: bool,
}

/// 一条变更的 diff 交付到了某个 rev（`change_delivered` 的载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeDeliveredFact {
    pub kind: String,
    pub scope: String,
    pub literal: String,
    pub rev: String,
}
