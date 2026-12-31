//! 审计流契约。哈希链与持久化由存储实现拥有。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 审计事件类别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKind {
    /// Agent 决策（plan/generate/evaluate/steer/abort 等）
    AgentDecision,
    /// Hook 触发
    HookTrigger,
    /// 自进化 change 操作（apply/test/commit/deploy/rollback/approve）
    #[serde(alias = "patch_operation")]
    ChangeOperation,
    /// 配额执法（拒绝/扣减）
    QuotaEnforcement,
    /// 认证/授权事件（登录、权限拒绝）
    Authz,
    /// 其他
    Custom(String),
}

/// 单条审计记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    /// 单调递增序号（由写入方分配）。
    pub seq: u64,
    pub timestamp: DateTime<Utc>,
    pub kind: AuditKind,
    /// 操作主体（agent id / user id / "system"）。
    pub actor: String,
    /// 关联对象（task id / change id / hook id）。
    pub target: String,
    /// 动作描述（如 "change.apply"、"hook.pre_prompt"）。
    pub action: String,
    /// 结构化详情。原样保存：审计记的是现场，脱敏会把它变成另一份字节。
    pub detail: serde_json::Value,
    /// 前一条记录的哈希；创世记录为 `"genesis"`。
    pub prev_hash: String,
    /// 本条记录哈希：blake3(seq‖timestamp‖kind‖actor‖target‖action‖detail‖prev_hash)。
    pub hash: String,
}

/// 审计流写入契约。
#[async_trait::async_trait]
pub trait AuditStream: Send + Sync {
    /// 追加一条记录。实现方负责序号分配与链式哈希（可用 [`AuditEvent::next`]）。
    async fn append(
        &self,
        kind: AuditKind,
        actor: &str,
        target: &str,
        action: &str,
        detail: serde_json::Value,
    ) -> crate::SFResult<AuditEvent>;

    /// 读取整链用于校验。
    async fn read_all(&self) -> crate::SFResult<Vec<AuditEvent>>;
}
