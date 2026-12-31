//! LLM 智能路由 — 多后端故障转移。
//! 当主 backend 返回 429（Rate Limit）或 402（Quota / Payment Required）时，
//! 自动切换到下一个配置的 backend。每次请求都优先尝试最高优先级（索引 0）的
//! backend，自然实现"主 API 恢复后切回"。

use async_trait::async_trait;
use cog_core::{AssistantMessageEvent, Message, SFError, SFResult, UpstreamFailure};
use futures::StreamExt;
use std::sync::Arc;
use tracing::warn;

use cog_core::LlmClient as LLMProvider;
use cog_core::{AssistantMessageEventStream, ChatOptions, ChatResponse, CompleteOptions};

/// 故障转移那一跳留多少帧给读者。
///
/// 观测层（`crate::observed`）在路由外面又起一跳，它转发事件时要和这一跳取同样
/// 的容量：下游读得慢，压力应当先落在路由这一跳上，与没有观测层时一模一样。
/// 两个 `64` 各写各的时候，这句「一样大」只是注释里的一句话——改一处就静默地
/// 让观测变成新瓶颈。所以这里是一个常量，观测层从它取。
// cap: fixed — 一次路由留多少帧待读者取；取 64 是为了让背压先落在这一跳
// keep: 删掉后一次路由留的帧无界，背压不落在这一跳而落到上游；由「让背压先落在这一跳」兜住
pub const ROUTING_STREAM_CAPACITY: usize = 64;

/// 从我们自己写出的错误文本里取回状态码。
///
/// 首字节之前从事件流里冒出来的 `Error` 事件不携带类型化原因——事件本身没有
/// 放状态码的地方——而这类事件常见于"响应不是 2xx"。provider 在那种情况下写的
/// 是固定格式 `API error (HTTP <code>)`，这里取回的是这个自有的代号，不是上游
/// 的用词。取不到就返回 `None`，不猜。
fn status_from_own_message(msg: &str) -> Option<u16> {
    const MARKER: &str = "(HTTP ";
    let start = msg.find(MARKER)? + MARKER.len();
    let rest = &msg[start..];
    let end = rest.find(')')?;
    rest[..end].trim().parse().ok()
}

/// 网关在「这个请求面上一个能接的上游都没有」时写进 503 正文里的机器可读原因。
///
/// 这个量与「试遍了都不行」在状态码上是同一个 503，在正文的散文上也同形（两句话
/// 都说得通），只有这一格能把它们分开。写在这里而不是照着正文那句中文判：那句话
/// 是给人看的，会随措辞改，而改的人不会知道有一层故障转移在认它。**写它的一方
/// 在网关**，所以这个词住在契约层，两处读同一份。
use cog_core::FACE_WITHOUT_A_MEMBER;

/// 这段错误文本是不是在说「这一面一个能接的成员都没有」。
///
/// 按 JSON 键值判，不认裸子串：正文是网关自己用 `serde_json` 拼的对象，键名与
/// 取值的形状是它控制的；拿裸词去命中，命中率取决于有没有别处刚好写到这个词。
/// 前缀（`API error (HTTP 503): `）由 provider 加在同一行里，所以从第一个 `{` 起
/// 取；取不到合法 JSON 就是没这句话。
fn names_a_face_without_a_member(msg: &str) -> bool {
    refusal_body(msg)
        .is_some_and(|v| v.get("reason").and_then(|r| r.as_str()) == Some(FACE_WITHOUT_A_MEMBER))
}

/// 网关那条池级拒绝自己报的"下次值得再问"的时刻，从同一份正文里取。
///
/// 与 [`names_a_face_without_a_member`] 读的是同一个对象：那句话在正文里留了原因，
/// 也留了时钟，两个都在这格 JSON 里。不另找一份来源（响应头也行），是因为换后端
/// 那一跳手上只有这段正文——事件里没有头，而为了拿头去等那一条失败的响应结束，
/// 会把换后端压在一个与我们无关的写日志动作后面。
fn declared_wait_in_body(msg: &str) -> Option<u64> {
    refusal_body(msg)?.get("retry_after_seconds")?.as_u64()
}

/// 网关那条拒绝正文的对象本身。取不到合法 JSON 就是没有这段正文。
fn refusal_body(msg: &str) -> Option<serde_json::Value> {
    let start = msg.find('{')?;
    let body = &msg[start..];
    serde_json::from_str::<serde_json::Value>(body)
        .or_else(|_| {
            // 后面可能还跟着别的散文；取到最后一个 `}` 为止。
            match body.rfind('}') {
                Some(end) => serde_json::from_str::<serde_json::Value>(&body[..=end]),
                None => serde_json::from_str::<serde_json::Value>(body),
            }
        })
        .ok()
}

/// 既没有类型化原因、也取不回我们自己的代号时，退到上游惯用的措辞上认。
///
/// 这一条是**降级路径**，不是判据的常态：有状态码的地方一律走
/// [`UpstreamFailure`]。认词的做法只在拿不到更硬信号时才启用，因为各家上游的
/// 措辞既不相同也不稳定——网关返回的体里曾出现 `retry_after_seconds` 恰好含
/// 数字而真实原因另有其物，凭文本判会把这类噪声当信号。返回的两个标志分别
/// 对应"像限流"和"像配额"，由调用方与各自的开关配对。
fn text_failover_flags(msg: &str) -> (bool, bool) {
    let lower = msg.to_lowercase();
    let rate = lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("429");
    let quota = lower.contains("quota exceeded")
        || lower.contains("payment required")
        || lower.contains("insufficient_quota")
        || lower.contains("402");
    (rate, quota)
}

/// 多后端故障转移 Provider。
/// - 每次请求按 backends 数组顺序尝试。
/// - `chat` 方法覆盖默认实现，在获取 `ChatResponse` 后检查 `error_message`，
///   匹配 429/402 时切换到下一个 backend。
/// - `chat_stream` 对初始连接 `Err` 做 failover；连接成功后再包一层"首内容
///   delta 之前的 Error 事件也可切换后端"（见 `wrap_with_failover`），内容
///   一旦开始下发即锁定后端，避免用户看到两个模型拼出的半份答案。
/// - `health_check` 只要任一 backend 健康即返回 `true`。
///
/// 实例由本 crate 的插件在自己装配时按 `llm_routing` 配置构造；本类型
/// 只管逐请求故障转移，不持有池级健康判定。
pub struct RoutingProvider {
    backends: Vec<Arc<dyn LLMProvider>>,
    max_attempts: usize,
    retry_on_429: bool,
    retry_on_402: bool,
}

impl RoutingProvider {
    pub fn new(
        backends: Vec<Arc<dyn LLMProvider>>,
        max_attempts: u32,
        retry_on_429: bool,
        retry_on_402: bool,
    ) -> Self {
        Self {
            backends,
            max_attempts: max_attempts as usize,
            retry_on_429,
            retry_on_402,
        }
    }

    /// 这个原因是否值得换下一个后端。
    ///
    /// 只有"换一个上游可能就成了"的两档才换：限流是分钟级信号，配额耗尽在
    /// 别的端点上未必同样耗尽。鉴权被拒、请求不合法换后端没用——那是我们这一
    /// 侧或凭证的问题，多试几个只会把同一个错误多报几遍。
    fn allows_failover(&self, cause: UpstreamFailure) -> bool {
        match cause {
            UpstreamFailure::RateLimited => self.retry_on_429,
            UpstreamFailure::QuotaExhausted => self.retry_on_402,
            _ => false,
        }
    }

    /// 是否切换到下一个后端。
    ///
    /// 判据的优先序是定的：有类型化原因就只认它；没有类型、但我们自己的错误
    /// 文本里带着状态码代号，就从代号翻出原因再判；两者都没有才退到认词。
    ///
    /// 唯一排在类型化原因之前的是一条**比状态码更具体**的声明：网关说「这一面
    /// 一个能接的成员都没有」。那个 503 是池级熔断——网关**一个上游都没试**，
    /// 所以换一条落在另一面上的后端不是重试同一件事，而是换了一件事；而 503 翻
    /// 出来的是 [`UpstreamFailure::ServerError`]，那一档在「换一个上游能解决吗」
    /// 上答的是「不知道」，正因如此它不能盖住这条更具体的声明。不挂
    /// `retry_on_429` / `retry_on_402` 两个开关：它们管的是「上游已经拒过一次，
    /// 要不要再花一次配额」，而这里一次都没发出去，换面的代价只是多一跳。
    /// `max_failover_attempts` 仍然是上界。
    fn should_failover(&self, failure: Option<UpstreamFailure>, message: Option<&str>) -> bool {
        if message.is_some_and(names_a_face_without_a_member) {
            return true;
        }
        if let Some(cause) = failure {
            return self.allows_failover(cause);
        }
        let Some(msg) = message else {
            return false;
        };
        if let Some(status) = status_from_own_message(msg) {
            return self.allows_failover(UpstreamFailure::from_status(status));
        }
        let (rate, quota) = text_failover_flags(msg);
        (rate && self.retry_on_429) || (quota && self.retry_on_402)
    }

    /// 换后端之前，把这一面说过的池级判词留下来；几条里留等得最久的那条。
    ///
    /// 每条拒绝都带着自己的证据，而这些证据不等价：`face_has_no_serving_member`
    /// 是池级判词（网关一个上游都没试），其余是单成员的说法。留下等得最久的那条
    /// 不是因为悲观，是因为它答的是"这一面最早什么时候可能有成员能接"——按更早
    /// 的那条定节拍，就是按一条已知不成立的时刻把下一次执行送进一个空的面上。
    fn keep_the_furthest_pool_refusal(
        kept: Option<ChatResponse>,
        seen: ChatResponse,
    ) -> Option<ChatResponse> {
        if !seen
            .error_message
            .as_deref()
            .is_some_and(names_a_face_without_a_member)
        {
            return kept;
        }
        match kept {
            Some(k) if k.retry_after_secs.unwrap_or(0) >= seen.retry_after_secs.unwrap_or(0) => {
                Some(k)
            }
            _ => Some(seen),
        }
    }

    /// [`Self::keep_the_furthest_pool_refusal`] 的流内版本：手上只有正文。
    fn keep_the_furthest_refusal_text(kept: Option<String>, seen: String) -> Option<String> {
        if !names_a_face_without_a_member(&seen) {
            return kept;
        }
        match kept {
            Some(k)
                if declared_wait_in_body(&k).unwrap_or(0)
                    >= declared_wait_in_body(&seen).unwrap_or(0) =>
            {
                Some(k)
            }
            _ => Some(seen),
        }
    }

    /// 换无可换时交回去的那一条：带着池级判词的那一条，不是最后试的那一个。
    ///
    /// 按"最后试的那一个"挑，最先试的那一面说的"这一面没有成员能服务"就被后一条
    /// 单成员的 429 盖掉：调用侧的闸门认的是前一句话里那格机器可读的原因，读不到
    /// 就不关闸，于是它按自己的节拍重来。2026-11-03 实测：openai 面每十分钟回一次
    /// 503、自报 7113 秒，紧跟着的另一面回 429，进程级闸门四十五分钟里一次都没关
    /// 上，同一个目标每十分钟再问一遍。最后那一条自己就是池级判词时以它为准——它
    /// 是这番话的最后一句。
    fn refuse_with_the_pool(carried: Option<ChatResponse>, last: ChatResponse) -> ChatResponse {
        let Some(pool) = carried else {
            return last;
        };
        if last
            .error_message
            .as_deref()
            .is_some_and(names_a_face_without_a_member)
        {
            return last;
        }
        pool
    }

    /// Wrap a backend stream so a rate-limit/quota `Error` event that arrives
    /// before the first content delta transparently fails over to the next
    /// backend. Non-content marker events (Start/TextStart/...) seen before the
    /// switch are discarded, so consumers observe one clean, well-formed stream.
    /// Once any content delta has been forwarded the backend is committed —
    /// switching then would show the user a half-answer from two models.
    fn wrap_with_failover(
        &self,
        first: AssistantMessageEventStream,
        first_idx: usize,
        messages: &[Message],
        options: &ChatOptions,
    ) -> AssistantMessageEventStream {
        let attempts = self.backends.len().min(self.max_attempts).max(1);
        let backends = self.backends.clone();
        let retry_on_429 = self.retry_on_429;
        let retry_on_402 = self.retry_on_402;
        let messages = messages.to_vec();
        let options = options.clone();

        let (out_stream, mut producer) =
            AssistantMessageEventStream::with_capacity(ROUTING_STREAM_CAPACITY);
        tokio::spawn(async move {
            let probe = RoutingProvider::new(backends, attempts as u32, retry_on_429, retry_on_402);
            let mut current = first;
            let mut idx = first_idx;
            // 换走之前，这一面说过的那句池级判词得跟着走。留正文而不留整条响应：
            // 事件里拿得到正文，拿响应还得等那一条流走到 `end()`——而 `end()` 之前
            // 还挂着一个与本跳无关的原始日志写。
            let mut carried: Option<String> = None;

            'backend: loop {
                let result_fut = current.result();
                let mut pending: Vec<AssistantMessageEvent> = Vec::new();
                let mut committed = false;

                while let Some(ev) = current.next().await {
                    if committed {
                        if producer.push(ev).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    match &ev {
                        AssistantMessageEvent::Error { error, .. } => {
                            let text = error.content();
                            if probe.should_failover(None, Some(&text)) && idx + 1 < attempts {
                                warn!(
                                    "Backend {} stream failed pre-content ({}), failing over to backend {}",
                                    idx, text, idx + 1
                                );
                                // 这一跳就是那条判词唯一会被丢掉的地方：换后端之后
                                // 读者只看得到最后一个后端的失败。
                                carried =
                                    RoutingProvider::keep_the_furthest_refusal_text(carried, text);
                                idx += 1;
                                match probe.backends[idx].chat_stream(&messages, &options).await {
                                    Ok(s) => {
                                        current = s;
                                        continue 'backend;
                                    }
                                    Err(e) => {
                                        warn!(
                                            "Backend {} connect failed during failover: {e}",
                                            idx
                                        );
                                    }
                                }
                            }
                            committed = true;
                            for p in pending.drain(..) {
                                if producer.push(p).await.is_err() {
                                    return;
                                }
                            }
                            if producer.push(ev).await.is_err() {
                                return;
                            }
                        }
                        AssistantMessageEvent::TextDelta { .. }
                        | AssistantMessageEvent::ThinkingDelta { .. }
                        | AssistantMessageEvent::ToolCallDelta { .. } => {
                            committed = true;
                            for p in pending.drain(..) {
                                if producer.push(p).await.is_err() {
                                    return;
                                }
                            }
                            if producer.push(ev).await.is_err() {
                                return;
                            }
                        }
                        _ => pending.push(ev),
                    }
                }

                // Stream ended: flush any markers of a delta-less reply, then
                // propagate the final response.
                for p in pending.drain(..) {
                    if producer.push(p).await.is_err() {
                        return;
                    }
                }
                let mut last = result_fut.await;
                if let Some(text) = carried.take() {
                    if !last
                        .error_message
                        .as_deref()
                        .is_some_and(names_a_face_without_a_member)
                    {
                        last.upstream_failure = status_from_own_message(&text)
                            .map(UpstreamFailure::from_status)
                            .or(Some(UpstreamFailure::ServerError));
                        last.retry_after_secs = declared_wait_in_body(&text);
                        last.error_message = Some(text);
                    }
                }
                producer.end(last);
                return;
            }
        });

        out_stream
    }
}

#[async_trait]
impl LLMProvider for RoutingProvider {
    fn prompt_manifest_for(&self, messages: &[Message], options: &ChatOptions) -> Option<String> {
        self.backends
            .first()?
            .prompt_manifest_for(messages, options)
    }

    async fn chat_stream(
        &self,
        messages: &[Message],
        options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        let attempts = self.backends.len().min(self.max_attempts).max(1);

        for i in 0..attempts {
            let backend = &self.backends[i];
            match backend.chat_stream(messages, options).await {
                Ok(stream) => {
                    return Ok(self.wrap_with_failover(stream, i, messages, options));
                }
                Err(e) => {
                    let err_str = format!("{e}");
                    warn!("Backend {} chat_stream failed: {}", i, err_str);
                    if self.should_failover(e.upstream_failure(), Some(&err_str))
                        && i + 1 < attempts
                    {
                        continue;
                    }
                    return Err(e);
                }
            }
        }

        Err(SFError::LLM("All LLM backends failed".into()))
    }

    async fn complete_stream(
        &self,
        prompt: &str,
        options: &CompleteOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        let chat_options = crate::utils::simple_options::chat_options_from(options);
        self.chat_stream(&[Message::user(prompt)], &chat_options)
            .await
    }

    async fn chat(&self, messages: &[Message], options: &ChatOptions) -> SFResult<ChatResponse> {
        let attempts = self.backends.len().min(self.max_attempts).max(1);
        // 同 [`Self::refuse_with_the_pool`]：换后端不能把前面那一面说过的池级判词弄丢。
        let mut carried: Option<ChatResponse> = None;

        for i in 0..attempts {
            let backend = &self.backends[i];
            let mut stream = match backend.chat_stream(messages, options).await {
                Ok(s) => s,
                Err(e) => {
                    let err_str = format!("{e}");
                    warn!("Backend {} chat_stream failed: {}", i, err_str);
                    if self.should_failover(e.upstream_failure(), Some(&err_str))
                        && i + 1 < attempts
                    {
                        continue;
                    }
                    return Err(e);
                }
            };

            // Drain the bounded event stream to completion before awaiting the
            // result. The producer task pushes events with backpressure and only
            // calls `end()` — which resolves `result()` — after its last push
            // succeeds. Once the channel fills, `push().await` blocks, so a
            // consumer that awaits `result()` without ever reading events
            // deadlocks both itself and the producer: the producer stalls on a
            // full channel and never reaches `end()`, and `result()` waits on a
            // oneshot that is never sent. A large reply (e.g. a structured JSON
            // extraction emitting more deltas than the stream capacity) hangs the
            // caller forever with no error and no timeout. Reading every event
            // lets the producer finish. This mirrors the drain each backend
            // provider already does in its own `chat()`.
            while stream.next().await.is_some() {}

            let response = stream.result().await;

            if self.should_failover(response.upstream_failure, response.error_message.as_deref()) {
                if i + 1 < attempts {
                    warn!(
                        backend = i,
                        cause = ?response.upstream_failure,
                        error = response.error_message.as_deref().unwrap_or("unknown"),
                        "Backend refused this call; failing over to the next backend"
                    );
                    carried = Self::keep_the_furthest_pool_refusal(carried, response);
                    continue;
                }
                let response = Self::refuse_with_the_pool(carried.take(), response);
                // 换无可换：把**这次失败的原始原因**带出去，而不是另造一句
                // 笼统的话。下游据此区分该等窗口复位还是该重试，丢在这里就
                // 只能再猜一遍文本。
                return Err(match response.upstream_failure {
                    // 上游若一并说了要等多久，就把它原样带出去：那是上游自己
                    // 报的复位时刻，比我们这边的策略退避更贴近事实。没说就
                    // 是 `None`，由下游的策略兜底，不再猜一遍。
                    Some(cause) => {
                        let wait = response.retry_after_secs;
                        SFError::upstream_refused_after(
                            cause,
                            response.error_message.unwrap_or_default(),
                            wait,
                        )
                    }
                    None => SFError::LLM(
                        response
                            .error_message
                            .unwrap_or_else(|| "All LLM backends refused this call".into()),
                    ),
                });
            }

            return Ok(response);
        }

        Err(SFError::LLM(
            "All LLM backends exhausted without a typed refusal".into(),
        ))
    }

    async fn health_check(&self) -> bool {
        for backend in &self.backends {
            if backend.health_check().await {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use cog_core::{AssistantMessageEvent, ContentBlock, Message, StopReason};

    struct MockProvider {
        response_text: String,
        error_msg: Option<String>,
        /// When true, emit a TextDelta before the Error event (post-content
        /// failure — must NOT trigger failover).
        mid_stream_error: bool,
        /// 传输层信号给出的失败类型，与真实 provider 一样与文本并行传递。
        upstream_failure: Option<UpstreamFailure>,
        /// 上游自己说的重试等待，与真实 provider 一样来自响应头。
        retry_after_secs: Option<u64>,
    }

    #[async_trait]
    impl LLMProvider for MockProvider {
        async fn chat(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<ChatResponse> {
            Ok(ChatResponse {
                content: vec![ContentBlock::text(self.response_text.clone())],
                api: "mock".into(),
                provider: "mock".into(),
                model: "mock".into(),
                response_id: None,
                usage: cog_core::Usage::default(),
                stop_reason: if self.error_msg.is_some() {
                    StopReason::Error
                } else {
                    StopReason::Stop
                },
                error_message: self.error_msg.clone(),
                upstream_failure: self.upstream_failure,
                retry_after_secs: self.retry_after_secs,
                timestamp: chrono::Utc::now(),
            })
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            let content = vec![ContentBlock::Text {
                text: self.response_text.clone(),
                text_signature: None,
            }];
            let response = ChatResponse {
                content: content.clone(),
                api: "mock".into(),
                provider: "mock".into(),
                model: "mock".into(),
                response_id: None,
                usage: cog_core::Usage::default(),
                stop_reason: if self.error_msg.is_some() {
                    StopReason::Error
                } else {
                    StopReason::Stop
                },
                error_message: self.error_msg.clone(),
                upstream_failure: self.upstream_failure,
                retry_after_secs: self.retry_after_secs,
                timestamp: chrono::Utc::now(),
            };
            let (stream, mut producer) = AssistantMessageEventStream::with_capacity(10);
            let _ = producer
                .push(AssistantMessageEvent::Start {
                    timestamp: chrono::Utc::now(),
                })
                .await;
            if self.error_msg.is_some() {
                if self.mid_stream_error {
                    let _ = producer
                        .push(AssistantMessageEvent::TextDelta {
                            content_index: 0,
                            delta: "partial".into(),
                            timestamp: chrono::Utc::now(),
                        })
                        .await;
                }
                let _ = producer
                    .push(AssistantMessageEvent::Error {
                        reason: StopReason::Error,
                        error: Message::assistant_text(self.error_msg.clone().unwrap_or_default()),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            } else {
                let _ = producer
                    .push(AssistantMessageEvent::TextEnd {
                        content_index: 0,
                        content: self.response_text.clone(),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
                let _ = producer
                    .push(AssistantMessageEvent::Done {
                        reason: StopReason::Stop,
                        message: Message::assistant_text(self.response_text.clone()),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            }
            producer.end(response);
            Ok(stream)
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &CompleteOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            self.chat_stream(&[], &ChatOptions::default()).await
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn test_failover_on_429() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 429 rate limit exceeded".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let response = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        let text: String = response
            .content
            .iter()
            .filter_map(|b| b.as_text())
            .collect();
        assert_eq!(text, "hello from secondary");
    }

    #[tokio::test]
    async fn test_failover_on_402() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 402 payment required".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let response = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        let text: String = response
            .content
            .iter()
            .filter_map(|b| b.as_text())
            .collect();
        assert_eq!(text, "hello from secondary");
    }

    #[tokio::test]
    async fn test_no_failover_when_disabled() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 429 rate limit exceeded".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, false, false);
        let response = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        assert!(response.error_message.is_some());
    }

    #[tokio::test]
    async fn test_all_backends_exhausted() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 429".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 402".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let result = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await;
        assert!(result.is_err());
    }

    /// 换无可换时带出去的是这次失败的原始原因与上游明说的等待，不是另造一句
    /// 笼统的话：重试时刻由消费这个错误的人算，明说的时长丢在这里，它就只剩
    /// 状态码可猜。
    #[tokio::test]
    async fn an_exhausted_router_carries_the_stated_wait_out() {
        let only = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error (HTTP 429): slow down".into()),
            mid_stream_error: false,
            upstream_failure: Some(UpstreamFailure::RateLimited),
            retry_after_secs: Some(90),
        });

        let router = RoutingProvider::new(vec![only], 3, true, true);
        let err = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect_err("换无可换时必须是 Err");

        assert_eq!(err.upstream_failure(), Some(UpstreamFailure::RateLimited));
        assert_eq!(err.retry_after_secs(), Some(90));
        assert!(!err.is_terminal_upstream_failure(), "限流是瞬时信号");
    }

    /// 一面说「这一面没有成员能服务」、另一面回 429 时，交回去的必须是前者。
    ///
    /// 后一条描述的是一个成员，前一条描述的是整面；把前者按"最后试的那一个"丢掉，
    /// 调用侧的池级闸门就认不出这句话了（它认的是正文里那格机器可读的原因），
    /// 于是只能按自己的节拍重来。2026-11-03 的现场：openai 面每十分钟回一次 503、
    /// 自报 7113 秒，紧随其后的另一面回 429，闸门四十五分钟里一次都没关上。
    fn a_pool_refusal() -> Arc<MockProvider> {
        Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some(format!(
                "API error (HTTP 503): {{\"error\":\"所有 LLM 上游当前不可用\",\"face\":\"openai\",\
                 \"reason\":\"{FACE_WITHOUT_A_MEMBER}\",\"retry_after_seconds\":7113}}"
            )),
            mid_stream_error: false,
            upstream_failure: Some(UpstreamFailure::ServerError),
            retry_after_secs: Some(7113),
        })
    }

    fn a_single_member_refusal() -> Arc<MockProvider> {
        Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error (HTTP 429): {\"error\":\"rate limited\"}".into()),
            mid_stream_error: false,
            upstream_failure: Some(UpstreamFailure::RateLimited),
            retry_after_secs: Some(20),
        })
    }

    /// 调用侧真正走的那条路：`chat_stream` + `result()`。
    #[tokio::test]
    async fn a_stream_that_ends_on_a_member_refusal_still_reports_the_pool_refusal() {
        let router = RoutingProvider::new(
            vec![a_pool_refusal(), a_single_member_refusal()],
            3,
            true,
            true,
        );
        let mut stream = router
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect("换后端在流里发生，连接本身是成功的");
        while stream.next().await.is_some() {}
        let response = stream.result().await;

        assert!(
            response
                .error_message
                .as_deref()
                .is_some_and(names_a_face_without_a_member),
            "最后一面的 429 把前一面的池级判词盖掉了：{:?}",
            response.error_message
        );
        assert_eq!(
            response.retry_after_secs,
            Some(7113),
            "交回去的等待要是池子自己报的那个，不是最后一个成员自己的"
        );
    }

    #[tokio::test]
    async fn a_chat_that_ends_on_a_member_refusal_still_reports_the_pool_refusal() {
        let router = RoutingProvider::new(
            vec![a_pool_refusal(), a_single_member_refusal()],
            3,
            true,
            true,
        );
        let err = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect_err("两面都拒了");

        assert!(
            err.to_string().contains(FACE_WITHOUT_A_MEMBER),
            "被后一条拒绝盖掉之后，调用侧的闸门认不出这句池级判词：{err}"
        );
        assert_eq!(err.retry_after_secs(), Some(7113));
    }

    /// 最后一面自己就是池级判词时以它为准：它是这番话的最后一句。
    #[tokio::test]
    async fn the_last_word_wins_when_it_is_itself_a_pool_refusal() {
        let router = RoutingProvider::new(
            vec![a_pool_refusal(), {
                let mut later = MockProvider {
                    response_text: "".into(),
                    error_msg: None,
                    mid_stream_error: false,
                    upstream_failure: Some(UpstreamFailure::ServerError),
                    retry_after_secs: Some(9_000),
                };
                later.error_msg = Some(format!(
                    "API error (HTTP 503): {{\"reason\":\"{FACE_WITHOUT_A_MEMBER}\",\
                     \"retry_after_seconds\":9000}}"
                ));
                Arc::new(later)
            }],
            3,
            true,
            true,
        );
        let err = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect_err("两面都拒了");

        assert_eq!(err.retry_after_secs(), Some(9_000));
    }

    #[tokio::test]
    async fn test_primary_success_no_failover() {
        let primary = Arc::new(MockProvider {
            response_text: "hello from primary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let response = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        let text: String = response
            .content
            .iter()
            .filter_map(|b| b.as_text())
            .collect();
        assert_eq!(text, "hello from primary");
    }

    /// 判据的优先序：类型化原因在场时，文本说什么都不改变结论。上游把配额写成
    /// 不带惯用词的措辞时，靠认词认不出，靠状态码才认得出。
    #[test]
    fn typed_cause_decides_even_when_the_text_says_nothing() {
        let router = RoutingProvider::new(Vec::new(), 3, true, true);

        assert!(router.should_failover(Some(UpstreamFailure::QuotaExhausted), None));
        assert!(router.should_failover(
            Some(UpstreamFailure::RateLimited),
            Some("temporarily out of capacity")
        ));

        // 类型说"不该换"，文本再怎么像限流也不换。
        assert!(
            !router.should_failover(Some(UpstreamFailure::Auth), Some("429 rate limit exceeded"))
        );
        assert!(!router.should_failover(Some(UpstreamFailure::ServerError), Some("quota exceeded")));
    }

    /// 没有类型时先认我们自己的状态码代号，再退到认词。
    #[test]
    fn own_status_marker_beats_vendor_wording() {
        let router = RoutingProvider::new(Vec::new(), 3, true, true);

        // 代号是 503（服务端故障）→ 不换，哪怕体里写着 "rate limit"。
        assert!(
            !router.should_failover(None, Some("API error (HTTP 503): upstream said rate limit"))
        );
        assert!(router.should_failover(None, Some("API error (HTTP 429): slow down")));
        assert!(router.should_failover(None, Some("API error (HTTP 402): pay up")));
    }

    /// 网关说「这一面一个能接的成员都没有」时，正文里那一格是**比 503 更具体**
    /// 的声明，必须盖过由 503 翻出来的 `ServerError`。
    ///
    /// 不判这一格时，这个 503 走的是类型化那条路：`from_status(503)` 是
    /// `ServerError`，而它在「换一个上游能解决吗」上答「不知道」，于是整个平台的
    /// 请求面在另一面还健康时照样失败——一条 anthropic 面的后端配在后面也用不上。
    #[test]
    fn a_face_without_a_member_is_worth_the_next_backend() {
        let router = RoutingProvider::new(Vec::new(), 3, true, true);
        let body = serde_json::json!({
            "error": "所有 LLM 上游当前不可用",
            "reason": FACE_WITHOUT_A_MEMBER,
            "face": "openai",
            "retry_after_seconds": 20044u64,
            "quota_window_secs": 2592000u64,
        })
        .to_string();

        // 真实形状：provider 把正文拼在状态码后面，类型化原因是 ServerError。
        assert!(router.should_failover(
            Some(UpstreamFailure::ServerError),
            Some(&format!("API error (HTTP 503): {body}"))
        ));
        // 没有类型化原因时也要认。
        assert!(router.should_failover(None, Some(&format!("API error (HTTP 503): {body}"))));

        // 同样一个 503、同样是「上游不可用」，但没有这一格 ⇒ 不换：那是真的
        // 服务端故障，换面的依据不在。
        assert!(!router.should_failover(
            Some(UpstreamFailure::ServerError),
            Some("API error (HTTP 503): {\"error\":\"所有 LLM 上游当前不可用\"}")
        ));
        // `reason` 是别的值（或不是 JSON）同样不换——判的是这一个值，不是有没
        // 有一个叫 reason 的键。
        assert!(!router.should_failover(
            None,
            Some("API error (HTTP 503): {\"reason\":\"upstream_overloaded\"}")
        ));
        assert!(!router.should_failover(
            None,
            Some(&format!("upstream said {FACE_WITHOUT_A_MEMBER}"))
        ));
    }

    /// 两个后端、索引 0 那一面空着：`chat()` 必须落到索引 1 上。
    #[tokio::test]
    async fn chat_fails_over_from_an_empty_face_to_the_next_backend() {
        let body = serde_json::json!({
            "error": "所有 LLM 上游当前不可用",
            "reason": FACE_WITHOUT_A_MEMBER,
            "face": "openai",
            "retry_after_seconds": 20044u64,
            "quota_window_secs": 2592000u64,
        })
        .to_string();
        let primary = Arc::new(MockProvider {
            response_text: String::new(),
            error_msg: Some(format!("API error (HTTP 503): {body}")),
            mid_stream_error: false,
            upstream_failure: Some(UpstreamFailure::ServerError),
            retry_after_secs: Some(20044),
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from the other face".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let response = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect("索引 0 那一面空着时，索引 1 上的后端必须被用上");
        let text: String = response
            .content
            .iter()
            .filter_map(|b| b.as_text())
            .collect();
        assert_eq!(text, "hello from the other face");
    }

    /// 换无可换时，回来的仍是那次 503 的原始原因与等待，不是「所有后端都拒了」
    /// 之类另造的一句：下游要据此决定等多久。
    #[tokio::test]
    async fn an_empty_face_with_no_next_backend_reports_the_original_refusal() {
        let body = serde_json::json!({
            "error": "所有 LLM 上游当前不可用",
            "reason": FACE_WITHOUT_A_MEMBER,
            "face": "openai",
            "retry_after_seconds": 20044u64,
            "quota_window_secs": serde_json::Value::Null,
        })
        .to_string();
        let only = Arc::new(MockProvider {
            response_text: String::new(),
            error_msg: Some(format!("API error (HTTP 503): {body}")),
            mid_stream_error: false,
            upstream_failure: Some(UpstreamFailure::ServerError),
            retry_after_secs: Some(20044),
        });

        let router = RoutingProvider::new(vec![only], 3, true, true);
        let err = router
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect_err("只有一条后端时，这个 503 必须原样出去");
        assert_eq!(err.upstream_failure(), Some(UpstreamFailure::ServerError));
        assert_eq!(err.retry_after_secs(), Some(20044));
    }

    /// 两个开关各自管一档；关掉的那档不换后端。
    #[test]
    fn each_switch_gates_its_own_cause() {
        let only_429 = RoutingProvider::new(Vec::new(), 3, true, false);
        assert!(only_429.should_failover(Some(UpstreamFailure::RateLimited), None));
        assert!(!only_429.should_failover(Some(UpstreamFailure::QuotaExhausted), None));

        let only_402 = RoutingProvider::new(Vec::new(), 3, false, true);
        assert!(!only_402.should_failover(Some(UpstreamFailure::RateLimited), None));
        assert!(only_402.should_failover(Some(UpstreamFailure::QuotaExhausted), None));
    }

    /// 状态码代号的解析只看我们自己写的那种固定形状，取不到就不认。
    #[test]
    fn status_marker_parsing_is_exact() {
        assert_eq!(
            status_from_own_message("API error (HTTP 429): x"),
            Some(429)
        );
        assert_eq!(
            status_from_own_message("API error (HTTP 503): x"),
            Some(503)
        );
        assert_eq!(status_from_own_message("429 rate limit"), None);
        assert_eq!(
            status_from_own_message("HTTP error: connection reset"),
            None
        );
    }

    #[tokio::test]
    async fn test_stream_failover_on_pre_content_error() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 429 rate limit exceeded".into()),
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let mut stream = router
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        let mut result_fut = stream.result();
        let mut saw_error = false;
        while let Some(ev) = stream.next().await {
            if matches!(ev, AssistantMessageEvent::Error { .. }) {
                saw_error = true;
            }
        }
        let response = (&mut result_fut).await;
        assert!(!saw_error, "pre-content error must be hidden by failover");
        let text: String = response
            .content
            .iter()
            .filter_map(|b| b.as_text())
            .collect();
        assert_eq!(text, "hello from secondary");
    }

    #[tokio::test]
    async fn test_stream_no_failover_after_content() {
        let primary = Arc::new(MockProvider {
            response_text: "".into(),
            error_msg: Some("API error: 429 rate limit exceeded".into()),
            mid_stream_error: true,
            upstream_failure: None,
            retry_after_secs: None,
        });
        let secondary = Arc::new(MockProvider {
            response_text: "hello from secondary".into(),
            error_msg: None,
            mid_stream_error: false,
            upstream_failure: None,
            retry_after_secs: None,
        });

        let router = RoutingProvider::new(vec![primary, secondary], 3, true, true);
        let mut stream = router
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        let mut result_fut = stream.result();
        let mut deltas = String::new();
        let mut saw_error = false;
        while let Some(ev) = stream.next().await {
            match ev {
                AssistantMessageEvent::TextDelta { delta, .. } => deltas.push_str(&delta),
                AssistantMessageEvent::Error { .. } => saw_error = true,
                _ => {}
            }
        }
        let response = (&mut result_fut).await;
        assert_eq!(deltas, "partial");
        assert!(saw_error, "post-content error must reach the consumer");
        assert_eq!(
            response.error_message.as_deref(),
            Some("API error: 429 rate limit exceeded")
        );
    }

    /// A backend whose `chat_stream` emits far more events than the stream
    /// capacity from a spawned producer task, exactly like the real OpenAI
    /// provider streaming a large reply. The producer can only reach `end()`
    /// (which resolves `result()`) if the consumer keeps reading; once the
    /// bounded channel fills, `push().await` blocks.
    struct HighVolumeProvider {
        events: usize,
        capacity: usize,
    }

    #[async_trait]
    impl LLMProvider for HighVolumeProvider {
        async fn chat(
            &self,
            messages: &[Message],
            options: &ChatOptions,
        ) -> SFResult<ChatResponse> {
            let mut stream = self.chat_stream(messages, options).await?;
            while stream.next().await.is_some() {}
            Ok(stream.result().await)
        }

        async fn chat_stream(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            let (stream, mut producer) = AssistantMessageEventStream::with_capacity(self.capacity);
            let events = self.events;
            tokio::spawn(async move {
                let content = vec![ContentBlock::text("done")];
                for i in 0..events {
                    // Blocks on backpressure once the channel is full and no
                    // consumer is draining — the deadlock trigger.
                    if producer
                        .push(AssistantMessageEvent::TextDelta {
                            content_index: 0,
                            delta: format!("chunk{i}"),
                            timestamp: chrono::Utc::now(),
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                let response = ChatResponse {
                    content,
                    api: "mock".into(),
                    provider: "mock".into(),
                    model: "mock".into(),
                    response_id: None,
                    usage: cog_core::Usage::default(),
                    stop_reason: StopReason::Stop,
                    error_message: None,
                    upstream_failure: None,
                    retry_after_secs: None,
                    timestamp: chrono::Utc::now(),
                };
                producer.end(response);
            });
            Ok(stream)
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &CompleteOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            self.chat_stream(&[], &ChatOptions::default()).await
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    /// `RoutingProvider::chat()` must drain the event stream before awaiting
    /// `result()`. Without the drain, a reply emitting more events than the
    /// stream capacity deadlocks: the producer blocks on a full channel and
    /// never calls `end()`, so `result()` waits forever with no error and no
    /// timeout. This hung every non-streaming `chat()` caller routed through
    /// `RoutingProvider` (notably the memory ingestor's structured extraction).
    /// The timeout turns a would-be hang into a test failure.
    #[tokio::test]
    async fn test_chat_drains_high_volume_stream_without_deadlock() {
        let backend = Arc::new(HighVolumeProvider {
            events: 500,
            capacity: 8,
        });
        let router = RoutingProvider::new(vec![backend], 1, true, true);

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            router.chat(&[Message::user("hi")], &ChatOptions::default()),
        )
        .await
        .expect("RoutingProvider::chat() deadlocked: it must drain the event stream before awaiting result()")
        .unwrap();

        assert_eq!(response.stop_reason, StopReason::Stop);
    }
}
