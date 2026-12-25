//! 一件交给名册上任意员工的活——场景与员工之间的那一层。
//!
//! 平台上有两类东西，形状很像、位置不同：**场景**知道要做什么（这一份材料
//! 该按什么判据看、答案写给谁），**员工**是会干活的通用智能体。场景不持有
//! 身份、不持有提示词、不占一个 actor；它只交出一件活，材料、做法、验收判据
//! 都在活里，谁接谁干。把这两者粘在一起的那种做法——给每个场景在平台里写
//! 一个专用分支、一段专用提示词、一次一次性模型调用——会让每个场景都变成
//! 一个写进平台的角色。
//!
//! 这是**内部材料/判词调用**的交接面，不是一条任务：它不进入任务图，不经过
//! 调度器、认领或任务行。一次 `answer` 就是场景把材料交给一个在册员工（或
//! 直接模型）并拿回答复与回执；需要改世界的工作仍然是任务，走唯一 PGE 图。
//!
//! - **材料与做法**：`input` 文档。[`super::prompt::PROMPT_CONTRACT_KEY`] 是
//!   做法（渲染成开头的 system 消息），[`super::prompt::REQUEST_KEYS`] 是这一次
//!   的请求（渲染在用户消息最前），[`super::prompt::MEDIA_KEY`] 是附件（渲染成
//!   内容块，不是 base64 文本）。
//! - **验收判据**：`acceptance`。可证伪的一句一句写，答案对不对由它判，不由
//!   接活的人的角色判。

use async_trait::async_trait;

/// 一次材料/判词交接的请求。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct WorkItem {
    /// 这一次交接的稳定身份，同时是接活员工一轮运行的 `task_id` 归属。
    pub id: String,
    /// 材料、做法与请求文档（键见 [`super::prompt`]）。
    pub input: serde_json::Value,
    /// 这一次活落在哪个场地；空表示调用方没有标注。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    /// 交活方写下的验收判据。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance: Vec<String>,
}

impl WorkItem {
    pub fn new(id: impl Into<String>, input: serde_json::Value) -> Self {
        Self {
            id: id.into(),
            input,
            venue: None,
            acceptance: Vec::new(),
        }
    }

    pub fn with_venue(mut self, venue: impl Into<String>) -> Self {
        self.venue = Some(venue.into());
        self
    }

    pub fn with_acceptance(mut self, acceptance: impl Into<String>) -> Self {
        self.acceptance.push(acceptance.into());
        self
    }
}

/// 一次直接员工/LLM 调用的回执：谁答的、答了什么、花了多久。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct WorkItemReceipt {
    pub id: String,
    /// 接活者的身份（名册员工 id 或直接模型标识）。
    pub worker: String,
    /// 员工原样交回的答复。
    pub answer: serde_json::Value,
    /// 从交出去到答回来经过的毫秒数。
    pub elapsed_ms: u64,
    /// 这一轮员工运行发出的事件（ReAct 步、工具、消息）；没有事件面时为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<crate::AgentEvent>,
}

/// 把一件材料工作交给一个接活者并拿回带署名与耗时的回执。
///
/// 这条面不碰任务图，也不写任务行：调用方拿到的就是答复本身和回执。
#[async_trait]
pub trait WorkItemHandoff: Send + Sync {
    async fn answer(&self, item: WorkItem) -> crate::SFResult<WorkItemReceipt>;
}

/// 交接服务由另一个插件在装配完成后发布；首次使用时才解析。
#[async_trait]
impl WorkItemHandoff for crate::LateService<dyn WorkItemHandoff> {
    async fn answer(&self, item: WorkItem) -> crate::SFResult<WorkItemReceipt> {
        let Some(handoff) = self.get() else {
            return Err(crate::SFError::Agent(
                "no work-item handoff was published in this process; the material call has \
                 nobody to hand it to"
                    .into(),
            ));
        };
        handoff.answer(item).await
    }
}

/// 员工答复里的那个 JSON 对象。
///
/// 答复的信封是 `{"result": "<text>"}`，正文里还可能再包一层围栏或一句解释；
/// 两种都要读穿。取不到对象时返回 `None` —— 交活的一方各自知道这一次没读到
/// 意味着什么，所以「没读到」的措辞留给它，不在这里写成一句通用的话。
pub fn answer_object(answer: &serde_json::Value) -> Option<serde_json::Value> {
    let text = match answer {
        serde_json::Value::Object(map) => match map.get("result") {
            Some(serde_json::Value::String(text)) => text,
            Some(other) => return Some(other.clone()),
            None => return Some(answer.clone()),
        },
        _ => return None,
    };
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(value);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if start >= end {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&trimmed[start..=end]).ok()
}

/// 员工答复的正文：信封里那个字符串，别的原样转成文本。
///
/// 判分、写页这些地方要的是答案本身；把信封原样交出去，被判的是一段 JSON
/// 包装，而分数或页面掉下来时读的人只会以为答错了。
pub fn answer_text(answer: &serde_json::Value) -> String {
    match answer {
        serde_json::Value::Object(map) => match map.get("result") {
            Some(serde_json::Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => answer.to_string(),
        },
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 员工交回 `{"result": "<text>"}`，正文里可能带围栏或一句话。
    #[test]
    fn the_answer_envelope_is_read_through() {
        let fenced = serde_json::json!({"result": "here you go:\n```json\n{\"a\": 1}\n```"});
        assert_eq!(answer_object(&fenced), Some(serde_json::json!({"a": 1})));

        let plain = serde_json::json!({"result": "{\"a\": 2}"});
        assert_eq!(answer_object(&plain), Some(serde_json::json!({"a": 2})));

        let direct = serde_json::json!({"a": 3});
        assert_eq!(answer_object(&direct), Some(serde_json::json!({"a": 3})));
    }

    /// 要正文的地方拿到的是答案本身，不是包着它的那层信封。
    #[test]
    fn the_answer_text_is_the_text_inside_the_envelope() {
        assert_eq!(answer_text(&serde_json::json!({"result": "4"})), "4");
        assert_eq!(answer_text(&serde_json::json!("4")), "4");
        assert_eq!(
            answer_text(&serde_json::json!({"result": {"n": 4}})),
            "{\"n\":4}"
        );
    }

    /// 读不出对象就是没读到，不是一个空对象。
    #[test]
    fn an_answer_without_an_object_reads_as_nothing() {
        assert_eq!(
            answer_object(&serde_json::json!({"result": "I cannot tell."})),
            None
        );
        assert_eq!(answer_object(&serde_json::json!("just text")), None);
    }
}
