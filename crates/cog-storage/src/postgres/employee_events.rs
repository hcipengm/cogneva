//! 员工事实的载荷形状：`employee`（注册，带工号）与 `employee_retired`。
//! 名册是它们的投影；旧的 `employee_number_allocated` 只读。

#[cfg(test)]
mod tests {

    /// 注册载荷拼出来的信封过得了检查：kind 在闭集里、subject 指向这个人。
    #[test]
    fn the_registration_fact_has_a_complete_envelope() {
        let payload = cog_core::EventPayload::EmployeeRegistered(
            cog_core::contract::event_employee::EmployeeRegisteredFact {
                agent_id: "employee:7".into(),
                role: "worker".into(),
                workspace_id: "default".into(),
                hostname: "host-1".into(),
                number: Some(7),
            },
        );
        let fields = payload.envelope("e-1", "probe", chrono::Utc::now());
        assert!(cog_core::contract::event_envelope::check(&fields).is_ok());
        assert_eq!(fields.kind, "employee");
        assert_eq!(fields.agent_id, "employee:7");
        assert_eq!(fields.workspace.as_deref(), Some("default"));
    }
}
