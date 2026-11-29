//! 一轮对话请求的构造，两处用例共用一份。
//!
//! 员工页那两条用例（「只说话不建任务」与「员工页起流或给失败」）各自抄了一遍
//! 同一个构造器：`permission_mode`、`platform` 这些格默认值一改，抄件里总有一份
//! 忘了跟——而两处的题面本来就不是这些格。

use std::sync::Arc;

use cog_core::Message;
use cog_gateway::chat::ConversationRequest;

/// 一人一句的一轮请求：平台是 web，权限用缺省，其余格子留空。
#[allow(dead_code)] // 共享的测试模块：只用到其中一部分的测试二进制里，另一部分就是「未用」
pub fn request(
    session: &str,
    text: &str,
    llm: Arc<dyn cog_core::LlmClient>,
) -> ConversationRequest {
    ConversationRequest {
        session_id: session.into(),
        owner: "owner".into(),
        messages: vec![Message::user(text)],
        original_text: None,
        arrival_id: None,
        llm,
        platform: Some("web".into()),
        device_id: None,
        model: None,
        permission_mode: "default".into(),
        permissions: None,
    }
}
