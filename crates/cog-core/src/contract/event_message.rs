//! `message_sent` 的载荷：一条消息被发出。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 一条消息被发出的载荷。
///
/// 正文可以外置：`artifact` 在时 `text` 为空，字节在 `artifact://<ns>/<id>`
/// 指向的那一份里。`causation` 是信封的因果，不进 `attributes`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageFact {
    pub from: String,
    pub to: String,
    pub kind: String,
    pub text: String,
    #[serde(skip)]
    pub session: Option<String>,
    /// 正文的存放处；`None` 表示正文内联在 `text`。
    pub artifact: Option<String>,
    /// 这条事实被写下的时刻（旧 attributes 的 `at`）。
    #[serde(skip)]
    pub at: DateTime<Utc>,
    /// 信封的 `causation_id`，不进 `attributes`。
    #[serde(skip)]
    pub causation: Option<String>,
}
