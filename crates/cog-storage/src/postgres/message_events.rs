//! 消息事实的写者：`cogneva_event` 上的 `message_sent`。会话是它的投影。

#[cfg(test)]
mod tests {

    /// 一条消息的信封拼得出来、过得了检查。
    #[test]
    fn a_message_has_a_complete_envelope() {
        let payload =
            cog_core::EventPayload::MessageSent(cog_core::contract::event_message::MessageFact {
                artifact: None,
                from: "a".into(),
                to: "b".into(),
                kind: "prompt".into(),
                text: "x".into(),
                session: None,
                causation: None,
                at: chrono::Utc::now(),
            });
        let fields = payload.envelope("e-1", "probe", chrono::Utc::now());
        assert!(cog_core::contract::event_envelope::check(&fields).is_ok());
        assert_eq!(fields.kind, "message_sent");
    }
}
