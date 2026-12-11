//! 员工的编制、更名与离场：三条事实，名册是它们的投影。
//!
//! 工号发出去的那一刻、一个人换了名字的那一刻、一个人离场的那一刻，都写进同一条
//! 只追加流。名册今天存在 Redis／etcd 上，是这三条事实的投影：投影坏了从流重建，
//! 反过来不行。
//!
//! 更名不改 `agent_id`：工号是人的身份，名字是他在哪台机器／叫什么。改名如果把
//! 人也换掉，历史里那两条事实就再也对不上同一个人；旧名因此必须留在流里，读的人
//! 问「现在叫什么」看最后一条，问「曾经叫什么」看整条流。
//!
//! 与意图、待办同形：一个 trait、三条 record，信封在这一处拼一次。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::EnvelopeFields;

/// 这条事实说的是谁：员工。
pub const EMPLOYEE_SUBJECT_KIND: &str = "employee";
/// 工号发出去。
pub const NUMBER_ALLOCATED: &str = "employee_number_allocated";
/// 一个人离场（工号不回收）。
pub const RETIRED: &str = "employee_retired";
/// 一个人换了名字（`employee` 聚合词下的 `renamed` 一步）。
///
/// 这是 step，不是新的 kind：更名仍属于员工这一族事实，读的人按 `kinds_of("employee")`
/// 一次就把它连同注册、离场一起读出来。
pub const RENAMED: &str = "renamed";

/// 更名那一条的载荷：同一个人从哪个名字换成哪个名字。
///
/// `agent_id` 是信封字段，不在这里重复；`at` 也只在构造幂等键时用，流上的发生时刻
/// 由信封的 `at` 回答。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployeeRenamedFact {
    #[serde(skip)]
    pub at: DateTime<Utc>,
    #[serde(skip)]
    pub agent_id: String,
    pub previous_name: String,
    pub next_name: String,
}

/// 一次更名是不是一条说得通的事实：两个名字都非空，而且确实换了。
///
/// 信封检查只看 `agent_id` 非空；名字这一层由写者在落库前问这一句。空名字进来会
/// 让「按名字找人」在一侧永远答空，而同名换名不是一次发生。
pub fn renamed_is_well_formed(previous: &str, next: &str) -> bool {
    !previous.trim().is_empty() && !next.trim().is_empty() && previous != next
}

/// 更名那一条的身份：人＋旧名＋新名＋那一刻。同一个人改名两次（A→B、B→C）
/// 是两条事实；同一对人名在不同时刻再写一次也是另一条事实。
pub fn renamed_idempotency(
    agent_id: &str,
    previous: &str,
    next: &str,
    at: DateTime<Utc>,
) -> String {
    format!(
        "{agent_id}:renamed:{previous}->{next}:{}",
        at.timestamp_millis()
    )
}

/// 更名那一条的信封。
pub fn envelope_of_renamed(
    agent_id: &str,
    previous_name: &str,
    next_name: &str,
    at: DateTime<Utc>,
    writer: &str,
    event_id: &str,
) -> EnvelopeFields {
    let fact = EmployeeRenamedFact {
        at,
        agent_id: agent_id.to_string(),
        previous_name: previous_name.to_string(),
        next_name: next_name.to_string(),
    };
    EnvelopeFields {
        event_id: event_id.to_string(),
        at: Utc::now(),
        kind: EMPLOYEE_SUBJECT_KIND.to_string(),
        step: RENAMED.to_string(),
        payload_version: 1,
        agent_id: agent_id.to_string(),
        task_id: None,
        causation_id: None,
        idempotency_key: renamed_idempotency(agent_id, previous_name, next_name, at),
        session: None,
        workspace: None,
        writer: writer.to_string(),
        // 与 `EventPayload::EmployeeRenamed` 走同一条序列化路：`to_value` 会把键排好，
        // 两处各写一遍 `to_string` 时字节顺序会分叉，而这条信封只该有一个拼法。
        attributes: serde_json::to_value(&fact)
            .expect("EmployeeRenamedFact is serializable")
            .to_string(),
    }
}

/// 离场那一条的身份：人＋那一刻。同一个人离场两次是两条事实（出去又回来，
/// 再走一次），不拿「人」单独做键。
pub fn retired_idempotency(agent_id: &str, at: DateTime<Utc>) -> String {
    format!("{agent_id}:retired:{}", at.timestamp_millis())
}

/// 离场那一条的信封。
pub fn envelope_of_retired(
    agent_id: &str,
    at: DateTime<Utc>,
    writer: &str,
    event_id: &str,
) -> EnvelopeFields {
    EnvelopeFields {
        event_id: event_id.to_string(),
        at: Utc::now(),
        kind: RETIRED.to_string(),
        step: "retired".into(),
        payload_version: 1,
        agent_id: agent_id.to_string(),
        task_id: None,
        causation_id: None,
        idempotency_key: retired_idempotency(agent_id, at),
        session: None,
        workspace: None,
        writer: writer.to_string(),
        attributes: serde_json::json!({ "at": at.to_rfc3339() }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 注册与离场可写；旧的发号词只读。
    #[test]
    fn the_registration_and_retirement_are_writable_and_the_old_number_word_is_readable() {
        assert!(crate::is_known_kind("employee"));
        assert!(crate::is_known_kind(RETIRED));
        assert!(!crate::is_known_kind(NUMBER_ALLOCATED));
        assert!(crate::LEGACY_KINDS.contains(&NUMBER_ALLOCATED));
    }

    /// 同一人再离场一次（不同时刻）是另一条事实。
    #[test]
    fn a_second_retirement_is_another_fact() {
        let a = DateTime::from_timestamp(100, 0).unwrap();
        let b = DateTime::from_timestamp(200, 0).unwrap();
        assert_ne!(
            retired_idempotency("employee:7", a),
            retired_idempotency("employee:7", b)
        );
    }

    /// 更名是员工族里的一步，信封过得了检查，旧名与新名都写在载荷里。
    #[test]
    fn a_rename_is_an_employee_fact_that_keeps_both_names() {
        let at = DateTime::from_timestamp(100, 0).unwrap();
        let fields = envelope_of_renamed("employee:7", "pod-a", "pod-b", at, "probe", "e-1");
        assert!(crate::contract::event_envelope::check(&fields).is_ok());
        assert_eq!(fields.kind, EMPLOYEE_SUBJECT_KIND);
        assert_eq!(fields.step, RENAMED);
        assert_eq!(fields.agent_id, "employee:7");
        let attributes: serde_json::Value =
            serde_json::from_str(&fields.attributes).expect("attributes are JSON");
        assert_eq!(attributes["previous_name"], "pod-a");
        assert_eq!(attributes["next_name"], "pod-b");
        assert!(attributes.get("agent_id").is_none(), "人不进载荷");
    }

    /// 同名换名、空名字都不是一次更名。
    #[test]
    fn a_rename_needs_two_different_non_empty_names() {
        assert!(renamed_is_well_formed("pod-a", "pod-b"));
        assert!(!renamed_is_well_formed("pod-a", "pod-a"));
        assert!(!renamed_is_well_formed("", "pod-b"));
        assert!(!renamed_is_well_formed("pod-a", "   "));
    }

    /// 同一个人两次更名（A→B、B→C）是两条事实。
    #[test]
    fn two_renames_of_one_person_are_two_facts() {
        let at = DateTime::from_timestamp(100, 0).unwrap();
        assert_ne!(
            renamed_idempotency("employee:7", "pod-a", "pod-b", at),
            renamed_idempotency("employee:7", "pod-b", "pod-c", at)
        );
        assert_ne!(
            renamed_idempotency("employee:7", "pod-a", "pod-b", at),
            renamed_idempotency(
                "employee:7",
                "pod-a",
                "pod-b",
                DateTime::from_timestamp(200, 0).unwrap()
            )
        );
    }
}
