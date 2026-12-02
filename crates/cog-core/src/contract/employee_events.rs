//! 员工的编制与离场：两条事实，名册是它们的投影。
//!
//! 工号发出去的那一刻、一个人离场的那一刻，都写进同一条只追加流。名册今天存在
//! Redis／etcd 上，是这两条事实的投影：投影坏了从流重建，反过来不行。
//!
//! 与意图、待办同形：一个 trait、两条 record，信封在这一处拼一次。

use chrono::{DateTime, Utc};

use crate::EnvelopeFields;

/// 这条事实说的是谁：员工。
pub const EMPLOYEE_SUBJECT_KIND: &str = "employee";
/// 工号发出去。
pub const NUMBER_ALLOCATED: &str = "employee_number_allocated";
/// 一个人离场（工号不回收）。
pub const RETIRED: &str = "employee_retired";

/// 离场那一条的身份：人＋那一刻。同一个人离场两次是两条事实（出去又回来，
/// 再走一次），不拿「人」单独做键。
pub fn retired_idempotency(agent_id: &str, at: DateTime<Utc>) -> String {
    format!("{agent_id}:retired:{}", at.timestamp_millis())
}

fn base_fields(
    kind: &str,
    subject_id: &str,
    idempotency_key: String,
    writer: &str,
    event_id: &str,
    attributes: serde_json::Value,
) -> EnvelopeFields {
    EnvelopeFields {
        event_id: event_id.to_string(),
        at: chrono::Utc::now(),
        kind: kind.to_string(),
        subject_kind: EMPLOYEE_SUBJECT_KIND.to_string(),
        subject_id: subject_id.to_string(),
        unit_of_work: subject_id.to_string(),
        step: "retired".into(),
        outcome: "ok".into(),
        idempotency_key,
        actor: subject_id.to_string(),
        writer: writer.to_string(),
        scope: "employee".into(),
        attributes: attributes.to_string(),
        causation_id: None,
        batch_id: None,
        session_id: None,
        attempt: 1,
        payload_version: 1,
    }
}

/// 离场那一条的信封。
pub fn envelope_of_retired(
    agent_id: &str,
    at: DateTime<Utc>,
    writer: &str,
    event_id: &str,
) -> EnvelopeFields {
    base_fields(
        RETIRED,
        agent_id,
        retired_idempotency(agent_id, at),
        writer,
        event_id,
        serde_json::json!({ "at": at.to_rfc3339() }),
    )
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
}
