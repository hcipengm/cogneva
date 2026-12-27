//! principle: feedback_a_row_per_commit_turns_the_row_rate_into_a_wal_wait_rate
//! 一次 LLM 调用的**正本**是一条事件，不是一行汇总。
//!
//! `gateway_llm_usage` 今天记着「这次调用花了多少」——它是唯一的一份，却只是「方便查」
//! 的形状：口径一变就得回填，行丢了就永远读不回来。事件流是只追加的正本，投影随时可
//! 重算，所以调用这件事该落进流里，汇总表是它的一道投影。
//!
//! 这一层只定义契约：网关进程只依赖 `cog-core`（契约层），连不到 `cog-storage`，所以
//! 「往流里追加一条调用事实」必须先是一个 trait，实现由装配层交进来。
//!
//! 两条形状上的讲究：
//!
//! - **幂等键取调用身份**，不是取时间：同一次调用重放（进程在写与答复之间没死成、
//!   重试打进来）写的是同一条事件，不是两条花费。`(writer, idempotency_key)` 上已有
//!   唯一约束，追加走 `DO NOTHING`。
//! - **事件带 `at`，但它是服务端时刻**，由写入口取自己的钟，不由调用方传。一个由被
//!   记账方自己填的时刻，回填与重放都会让它漂。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 一次调用两边的原始正文，与指针一起在调用边界写一次。
///
/// 正文本身落到既有正文载体（大对象存储，`oid` 指针），事件载荷只
/// 带指针（`request_sha256` / `request_bytes` / `response_sha256` /
/// `response_bytes` / `response_seen_bytes`）。窗口聚合只读事件列，不读正文。
/// `response_seen_bytes` 单独记上游一共发了多少——流被中途放开时它与
/// `response_bytes` 不相等，那一截没有副本。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmCallBodies {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_seen_bytes: Option<u64>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl LlmCallBodies {
    /// 从两边的原始字节拼出这一份正文记录；`None` 是这一侧没有正文。
    pub fn from_bytes(
        request: Option<&[u8]>,
        response: Option<&[u8]>,
        response_seen_bytes: Option<u64>,
    ) -> Self {
        let response_seen_bytes = response_seen_bytes.or(response.map(|b| b.len() as u64));
        Self {
            request: request.map(|b| String::from_utf8_lossy(b).into_owned()),
            request_sha256: request.map(sha256_hex),
            request_bytes: request.map(|b| b.len() as u64),
            response: response.map(|b| String::from_utf8_lossy(b).into_owned()),
            response_sha256: response.map(sha256_hex),
            response_bytes: response.map(|b| b.len() as u64),
            response_seen_bytes,
        }
    }

    /// 从两份已经编码好的文本拼出这一份正文记录。
    pub fn from_texts(request: Option<String>, response: Option<String>) -> Self {
        let request_bytes = request.as_ref().map(|s| s.len() as u64);
        let response_bytes = response.as_ref().map(|s| s.len() as u64);
        Self {
            request_sha256: request.as_deref().map(|s| sha256_hex(s.as_bytes())),
            request_bytes,
            response_sha256: response.as_deref().map(|s| sha256_hex(s.as_bytes())),
            response_bytes,
            response_seen_bytes: response_bytes,
            request,
            response,
        }
    }
}

/// 一次上游调用，作为一条事实。
///
/// 字段是「这次调用花了多少、为谁花的、成没成」这几件事本身，加上两边的原始
/// 输入输出（[`LlmCallBodies`]）。这条事件是唯一正本：用量投影、续跑与取证
/// 都从这里读，不再有第二张留底表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmCall {
    /// 调用身份。幂等键由它导出：同一次调用无论重放几次，账上只有一条。
    pub call_id: String,
    /// 服务这一次调用的上游池身份。
    pub upstream: String,
    /// 线协议族（`openai` / `anthropic`）。
    pub api_style: String,
    /// 上游配置里那个真模型名。
    pub model: String,
    /// 平台的结果词（`ok`、`refused_by_budget`、`error` …），与用量行同一套。
    pub result: String,
    /// 输入 token。
    pub input_tokens: u64,
    /// 输出 token。
    pub output_tokens: u64,
    /// 命中前缀缓存的 token。读侧按人/按工作区判花销时要它（缓存便宜得多）。
    pub cached_tokens: u64,
    /// **写进**缓存的那部分 token（Anthropic 的 cache_creation）。旧表的
    /// `tokens_cache_created` 列有它，事件流原先没带——读切换后那一半读数会掉成
    /// 「没人量过」，而它是命中率的分母之一。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_created_tokens: Option<u64>,
    /// 调用来源（`interactive`／`gateway_pool`／…）。读侧按来源分桶时要它。
    pub origin: String,
    /// 这次调用记在谁头上；`None` 是这条连接没有身份。按人判预算要它。
    pub owner: Option<String>,
    /// 这一次调用花了多久，毫秒；`None` 表示落账那一刻它已经不在手里了。
    ///
    /// 不用 0 顶替：0 毫秒是一次真实读数（本地拒调用就是 0），把它与「不知道」
    /// 写成同一个数，正是这一族最忌的形状。拿到答复的那一处才有这个数，落账的那
    /// 一处未必有。
    pub latency_ms: Option<u64>,
    /// 这次调用是为哪个任务花的；`None` 表示不是任务发起的。信封的 `task_id`。
    #[serde(skip)]
    pub task_id: Option<String>,
    /// 发起方身份。
    pub actor: String,
    /// 这一笔花掉的钱（微单位），`None` 表示没有定价过。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<i64>,
    /// 用哪本价目表的哪一档算的（`<book>@<currency>`）。没有它就算不出币种。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_book: Option<String>,
    /// 这一笔调用属于哪一批（批量合并调用那一路打的戳）；`None` 是单独一次调用。
    ///
    /// 它写在**信封**上而不是载荷里：`batch_id` 本来就是信封的一列，问「这一批一起花了
    /// 多少」是它的用途；放进 `attributes` 会让读者要么按列、要么按 JSON 取键，两条路
    /// 各读一半（2026-11-22 实测：写的人放载荷、读的人按列，恒答「这一批没有记录」）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    /// 这一次调用属于哪一段会话；`None` 是这条连接没有会话。信封的 `session`。
    #[serde(skip)]
    pub session: Option<String>,
    /// 配速那一拍的读数，JSON 文本（`measured_upstreams / allowance / spent /
    /// reserve / window_start`）。它原先只存在汇总表的列里，而那正是「停写汇总表
    /// 就会丢掉的东西」——搬进事件之后，行才真的只是它的投影。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace: Option<String>,

    // ---- 用量行上本来就有、载荷此前没有的几格（EV15）。停写行之前必须先在这里。 ----
    /// 输出里有多少是模型想出来的；`None` 是上游没说。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_reasoning: Option<u64>,
    /// 拒绝的原因分类（配额/配速/熔断…）；只有拒绝行有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_kind: Option<String>,
    /// 「什么时候可以再来」；只有拒绝行有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    /// 这次调用的计量结局（`read`/`absent`/…）：读面靠它分清「上游说零」与「上游没开口」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_outcome: Option<String>,
    /// 发请求前的输入估算；`None` 是没有估算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_input: Option<u64>,
    /// 哪一级额度拒的（人/工作区/任务）；只有拒绝行有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_scope: Option<String>,
    /// 模型侧为什么停了（`stop`／`length`／`tool_calls`／`content_filter` …）。
    /// 平台的结果词说的是调用成没成，这一格说的是模型自己停在哪。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// 首字时延（毫秒）；`None` 是没量到（非流式或没有内容帧）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    /// 提示清单：这一次发出去的每段 sha256（JSON 数组）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_manifest: Option<String>,
    /// 装配时挤掉了多少条更早的消息。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_dropped: Option<u32>,
    /// 请求正文的封口读数与载体指针（正文在已有正文载体里）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_bytes: Option<u64>,
    /// 响应正文的封口读数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_seen_bytes: Option<u64>,
    /// 请求正文的大对象指针（`large_object.oid`）；没有正文为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_oid: Option<u32>,
    /// 响应正文的大对象指针。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_body_oid: Option<u32>,
    /// 这条调用属于哪个角色阶段（例如 `task:1:0:generated`）；调用边界盖章，
    /// 让一条调用天生能定位到它的阶段，不靠时间窗反推。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// 写入/回读时手上的原始请求正文。**不进 `attributes`**（事件只带指针与封口读数）。
    #[serde(skip)]
    pub request_body: Option<String>,
    /// 同上，响应正文。
    #[serde(skip)]
    pub response_body: Option<String>,
    /// 写入口取自己的钟填进来的时刻。
    pub at: DateTime<Utc>,
}

impl LlmCall {
    /// 把正文记录里的封口读数抄到调用事件上；正文本身不进事件。
    pub fn with_bodies(mut self, bodies: &LlmCallBodies) -> Self {
        self.request_sha256 = bodies.request_sha256.clone();
        self.request_bytes = bodies.request_bytes;
        self.response_sha256 = bodies.response_sha256.clone();
        self.response_bytes = bodies.response_bytes;
        self.response_seen_bytes = bodies.response_seen_bytes;
        self
    }
}

/// 用量行与调用事件里同一格的两种键名。
///
/// 行用 `tokens_*`／`task`，事件用 `*_tokens`／`task_id`。逐格相等的判据按这张表
/// 取值——按名字直接比，这五格会被读成「事件里没有」。表只有这一处。
pub const USAGE_CELL_MAP: &[(&str, &str)] = &[
    ("tokens_input", "input_tokens"),
    ("tokens_output", "output_tokens"),
    ("tokens_cached", "cached_tokens"),
    ("tokens_cache_created", "cache_created_tokens"),
    ("task", "task_id"),
];

/// 行字段名 → 事件键名。
pub fn event_key_for_row_field(row_field: &str) -> Option<&'static str> {
    USAGE_CELL_MAP
        .iter()
        .find(|(row, _)| *row == row_field)
        .map(|(_, key)| *key)
}

/// 事件键名 → 行字段名。
pub fn row_field_for_event_key(key: &str) -> Option<&'static str> {
    USAGE_CELL_MAP
        .iter()
        .find(|(_, event)| *event == key)
        .map(|(row, _)| *row)
}

/// 这一次请求发出去的提示由哪些段组成：每段一条 sha256，按发送顺序。
///
/// 段是请求体里的每一条 message（系统提示、历史、工具结果各算一段）。哈希让「当时
/// 模型看到的是哪几段」在留底过期之后仍答得出来——前提是每一段的载体永久（见
/// `EVIDENCE_CARRIERS`）。`None` 是这条路径手上没有请求体（探测类调用自己拼 JSON）。
pub fn prompt_manifest(request_body: &[u8]) -> Option<String> {
    let body: serde_json::Value = serde_json::from_slice(request_body).ok()?;
    let body = body.as_object()?;
    // 没有 `messages` 的请求（探测类调用自己拼的 JSON）没有前缀可言。
    body.get("messages")?.as_array()?;
    // 清单的算法只有一处（`prompt_prefix::manifest`）：写的人与读的人算同一份，
    // 否则「前缀没断」与「读的人算短了一截」在读数上同形。
    Some(super::prompt_prefix::manifest_json(body))
}

/// 一笔调用的身份：由它落下的那一行派生。
///
/// live 落账与回填都走这一个拼法——两条路各拼一次时，同一行会被写成两条事件、
/// 记两笔钱。行先写、事件后写，回填手上也只有行，所以身份只能从行来。
pub fn llm_call_id(row_id: &str) -> String {
    format!("row:{row_id}")
}

/// 事件 id：由调用身份派生，同一笔调用重放几次都写同一个主键。
///
/// **只有这一份拼法**：实时落账（`usage_landing_tx`）与回填（`usage_backfill`）
/// 写的是同一笔调用，主键也必须相同，否则同一笔会在流上出现两次——2026-11-29
/// 现网 `usage-parity --require-zero` 实测：流比行多 15 条，正是两条路各按自己
/// 的拼法派生 id，事务里那条（writer=部署名）与回填那条（writer=gateway）谁也
/// 不与谁冲突。
pub fn llm_call_event_id(call_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("llm_call:{call_id}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

impl LlmCall {
    /// 幂等键：**调用身份**，不是时刻也不是内容哈希。
    ///
    /// 重放保护要的是「同一次调用只记一条」。用内容哈希做不到——同样的提示词打两次
    /// 是真花了两次钱；用时刻做不到——重试那一刻与第一次不是同一个数。
    pub fn idempotency_key(&self) -> String {
        self.call_id.clone()
    }

    /// 载荷：事件正文，`attributes` 列直接存它的 JSON。
    pub fn attributes(&self) -> serde_json::Value {
        serde_json::json!({
            "upstream": self.upstream,
            "api_style": self.api_style,
            "model": self.model,
            "result": self.result,
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
            "cached_tokens": self.cached_tokens,
            "cache_created_tokens": self.cache_created_tokens,
            "origin": self.origin,
            "owner": self.owner,
            "latency_ms": self.latency_ms,
            "pace": self.pace,
            "cost_micros": self.cost_micros,
            "price_book": self.price_book,
            "batch_id": self.batch_id,
            "tokens_reasoning": self.tokens_reasoning,
            "refusal_kind": self.refusal_kind,
            "retry_after_secs": self.retry_after_secs,
            "usage_outcome": self.usage_outcome,
            "estimated_input": self.estimated_input,
            "refused_scope": self.refused_scope,
            "finish_reason": self.finish_reason,
            "ttft_ms": self.ttft_ms,
            "prompt_manifest": self.prompt_manifest,
            "prompt_dropped": self.prompt_dropped,
            "request_sha256": self.request_sha256,
            "request_bytes": self.request_bytes,
            "request_body_oid": self.request_body_oid,
            "response_sha256": self.response_sha256,
            "response_bytes": self.response_bytes,
            "response_seen_bytes": self.response_seen_bytes,
            "response_body_oid": self.response_body_oid,
            "stage": self.stage,
        })
    }
}

impl LlmCall {
    /// 从流里读回来：`attributes` 那一列就是 [`Self::attributes`] 写下去的 JSON。
    ///
    /// 与写侧同一个字段表：加一格时两边一起改，漏一边的代价是——读回来少一格
    /// 就是 `None`，而 `None` 在读数上读作「这次调用没有这一格」，不是一个
    /// 解析错误。所以读不出来的整个调用返回 `None`，由调用方如实说「读不回来」。
    pub fn from_attributes(
        call_id: String,
        actor: String,
        attributes: &serde_json::Value,
        at: DateTime<Utc>,
    ) -> Option<Self> {
        let text = |key: &str| {
            attributes
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let number = |key: &str| attributes.get(key).and_then(serde_json::Value::as_u64);
        Some(Self {
            call_id,
            upstream: text("upstream")?,
            api_style: text("api_style")?,
            model: text("model")?,
            result: text("result")?,
            input_tokens: number("input_tokens")?,
            output_tokens: number("output_tokens")?,
            cached_tokens: number("cached_tokens")?,
            cache_created_tokens: number("cache_created_tokens"),
            origin: text("origin")?,
            owner: text("owner"),
            latency_ms: number("latency_ms"),
            task_id: text("task_id"),
            actor,
            cost_micros: attributes
                .get("cost_micros")
                .and_then(serde_json::Value::as_i64),
            price_book: text("price_book"),
            batch_id: text("batch_id"),
            session: text("session"),
            pace: text("pace"),
            tokens_reasoning: number("tokens_reasoning"),
            refusal_kind: text("refusal_kind"),
            retry_after_secs: number("retry_after_secs"),
            usage_outcome: text("usage_outcome"),
            estimated_input: number("estimated_input"),
            refused_scope: text("refused_scope"),
            finish_reason: text("finish_reason"),
            ttft_ms: number("ttft_ms"),
            prompt_manifest: text("prompt_manifest"),
            prompt_dropped: number("prompt_dropped").map(|n| n as u32),
            request_sha256: text("request_sha256"),
            request_bytes: number("request_bytes"),
            request_body_oid: number("request_body_oid").map(|n| n as u32),
            response_sha256: text("response_sha256"),
            response_bytes: number("response_bytes"),
            response_seen_bytes: number("response_seen_bytes"),
            response_body_oid: number("response_body_oid").map(|n| n as u32),
            stage: text("stage"),
            request_body: None,
            response_body: None,
            at,
        })
    }
}

/// 从一段自由文本里取出最外层的 JSON 对象/数组（允许 ```json 围栏或前后有散文）。
///
/// 运行时的交付物判定与 PGE 从 `llm_call` 响应重算阶段输出共用这一个函数：
/// 两边各写一份时，一边认得的答案另一边会读成「没有交付物」。
pub fn try_extract_json(text: &str) -> Option<serde_json::Value> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str(trimmed) {
            return Some(v);
        }
    }
    if let Some(start) = trimmed.find("```json") {
        let after_open = &trimmed[start + 7..];
        if let Some(end) = after_open.find("```") {
            let inner = after_open[..end].trim();
            if let Ok(v) = serde_json::from_str(inner) {
                return Some(v);
            }
        }
    }
    let start_obj = trimmed.find('{');
    let start_arr = trimmed.find('[');
    let start = match (start_obj, start_arr) {
        (Some(o), Some(a)) => Some(o.min(a)),
        (Some(o), None) => Some(o),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    }?;
    let substr = &trimmed[start..];
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    let mut end = None;
    for (i, ch) in substr.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + ch.len_utf8());
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    serde_json::from_str(&substr[..end]).ok()
}

/// 这一趟最后交付什么：想里带着 JSON 交付物就用它；没有，那句想本身就是交付物。
pub fn build_result_from_thought(thought: &str) -> serde_json::Value {
    match try_extract_json(thought) {
        Some(v) if !v.is_null() && v != serde_json::json!({}) => v,
        _ => serde_json::json!({ "result": thought }),
    }
}

/// 从一条 `llm_call` 的响应原文重算角色的答案对象（与运行时交付物规则同一份）。
///
/// 客户端的响应正文是序列化后的 `ChatResponse`：按顺序把 text/thinking 块拼成
/// 模型那一轮说的话，再套同一个交付物提取规则。重算不出来返回 `None`。
pub fn role_result_from_call(record: &LlmCall) -> Option<serde_json::Value> {
    let response = record.response_body.as_deref()?;
    let value: serde_json::Value = serde_json::from_str(response).ok()?;
    if let Some(blocks) = value.get("content").and_then(|c| c.as_array()) {
        let mut thought = String::new();
        for block in blocks {
            let kind = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
            let text = match kind {
                "text" => block.get("text").and_then(|t| t.as_str()),
                "thinking" | "reasoning" => block
                    .get("thinking")
                    .or_else(|| block.get("text"))
                    .and_then(|t| t.as_str()),
                _ => None,
            };
            if let Some(text) = text {
                thought.push_str(text);
            }
        }
        if !thought.trim().is_empty() {
            return Some(build_result_from_thought(&thought));
        }
    }
    if let Some(text) = value.as_str() {
        return Some(build_result_from_thought(text));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call() -> LlmCall {
        LlmCall {
            call_id: "call-1".into(),
            upstream: "anthropic".into(),
            api_style: "anthropic".into(),
            model: "claude".into(),
            result: "ok".into(),
            input_tokens: 120,
            output_tokens: 30,
            cached_tokens: 80,
            cache_created_tokens: Some(40),
            origin: "interactive".into(),
            owner: Some("alice".into()),
            latency_ms: Some(900),
            task_id: Some("t-1".into()),
            actor: "employee-1".into(),
            cost_micros: Some(-12),
            price_book: Some("default@USD".into()),
            batch_id: Some("t-1".into()),
            session: Some("s-1".into()),
            pace: Some("{\"spent\":1}".into()),
            tokens_reasoning: None,
            refusal_kind: None,
            retry_after_secs: None,
            usage_outcome: None,
            estimated_input: None,
            refused_scope: None,
            finish_reason: None,
            ttft_ms: None,
            prompt_manifest: None,
            prompt_dropped: None,
            request_sha256: None,
            request_bytes: None,
            response_sha256: None,
            response_bytes: None,
            response_seen_bytes: None,
            request_body_oid: None,
            response_body_oid: None,
            stage: None,
            request_body: None,
            response_body: None,
            at: Utc::now(),
        }
    }

    /// 写下去的那份载荷读得回来，逐格相同：读侧不必再拼一份键名表。
    #[test]
    fn a_written_call_reads_back_the_same() {
        let original = call();
        let back = LlmCall::from_attributes(
            original.call_id.clone(),
            original.actor.clone(),
            &original.attributes(),
            original.at,
        )
        .expect("这一份载荷该读得回来");
        // `task_id`／`session` 是信封的列，不在载荷字节里：读回来的这两格是 `None`，
        // 其余逐格相同。它们由写入口按信封参数填回（`EventPayload::LlmCall` 的 envelope）。
        let mut expected = original.clone();
        expected.task_id = None;
        expected.session = None;
        assert_eq!(back, expected);
    }

    /// 缺一格必填就是读不回来——返回 `None`，不拿默认值把它补成一次正常的调用。
    #[test]
    fn a_payload_missing_a_required_cell_is_not_a_call() {
        let mut attributes = call().attributes();
        attributes.as_object_mut().unwrap().remove("model");
        assert!(
            LlmCall::from_attributes("c".into(), "a".into(), &attributes, Utc::now()).is_none()
        );
    }
}
