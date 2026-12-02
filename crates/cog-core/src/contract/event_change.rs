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
    pub change_scope: String,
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
    pub change_scope: String,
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
    pub change_scope: String,
    pub literal: String,
    pub rev: String,
}

/// 一条变更候选被生成（`change_candidate` 的载荷）。
///
/// 形状与 `candidate_attributes` 相同：`status` 是候选自己报的状态词，
/// `created_at` 是 RFC3339 文本，`tiering` 与 `eval_summary` 是产生它们的
/// crate 的 JSON。`artifact_id` 是信封的 subject，不进 `attributes`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeCandidateFact {
    pub kind: String,
    pub status: String,
    pub description: String,
    pub content: String,
    pub created_at: String,
    pub eval_summary: Option<serde_json::Value>,
    pub tiering: Option<serde_json::Value>,
    pub unit_of_work: Option<String>,
    #[serde(skip)]
    pub artifact_id: String,
    #[serde(skip)]
    pub actor: String,
    #[serde(skip)]
    pub change_scope: String,
}

impl ChangeCandidateFact {
    /// 从产生它的那一面交上来的候选拼出载荷。
    pub fn from_candidate(
        candidate: &crate::contract::reflection::ChangeCandidate,
        actor: impl Into<String>,
        scope: impl Into<String>,
    ) -> Self {
        Self {
            kind: candidate.kind.clone(),
            status: candidate.recorded_status.clone(),
            description: candidate.description.clone(),
            content: candidate.content.clone(),
            created_at: candidate.created_at.to_rfc3339(),
            eval_summary: candidate
                .eval_summary
                .as_ref()
                .and_then(|report| serde_json::to_value(report).ok()),
            tiering: candidate
                .tiering
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok()),
            unit_of_work: candidate.unit_of_work.clone(),
            artifact_id: candidate.artifact_id.clone(),
            actor: actor.into(),
            change_scope: scope.into(),
        }
    }
}
