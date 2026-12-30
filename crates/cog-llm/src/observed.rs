use async_trait::async_trait;
use cog_core::{
    AssistantMessageEvent, AssistantMessageEventStream, ChatOptions, ChatResponse, CompleteOptions,
    LlmClient, Message, SFResult,
};
use futures::StreamExt;
use std::sync::Arc;
use std::time::Instant;

use crate::observable::{global_observable, CallFailure, LlmObservable};

/// 观测那一跳的容量。
///
/// 这层是旁路：它要把事件原样交给下游，又只有把流读到底才知道这一跳的结果，
/// 所以只能自己再起一跳。容量取与路由层相同的大小——观测不该成为新的瓶颈，
/// 下游读得慢时压力先落在路由那一跳上，与没有这层时一致。
// cap: fixed — 路由那一跳的容量本身；两处相等是这条旁路不成为新瓶颈的全部理由
// keep: 删掉后旁路成为新瓶颈，路由那一跳的背压不再先落在它身上；由「两处相等」兜住
const FORWARD_CAPACITY: usize = crate::routing::ROUTING_STREAM_CAPACITY;

pub struct ObservedLlmClient {
    inner: Arc<dyn LlmClient>,
    obs: Arc<LlmObservable>,
}

impl ObservedLlmClient {
    pub fn new(inner: Arc<dyn LlmClient>) -> Self {
        Self::with_observable(inner, global_observable())
    }

    /// 用指定的计数器装配。进程里只有插件建的那一个实例、拿的也是全局那份；
    /// 允许注入是为了让断言不必去读全进程共享的计数器。
    pub fn with_observable(inner: Arc<dyn LlmClient>, obs: Arc<LlmObservable>) -> Self {
        Self { inner, obs }
    }

    pub fn inner(&self) -> Arc<dyn LlmClient> {
        self.inner.clone()
    }

    /// 一次**调用**的收尾读数。
    ///
    /// 按最终响应记账：成功记 usage，失败只记一次错误。**不按上游换过几次
    /// 后端记**——路由为了绕开限流会在一条流里换后端，那是路由的事；在这里
    /// 重数一遍会把同一次调用报成多次，按用量算的成本就随换手次数涨价了。
    fn record_response(&self, response: &ChatResponse, latency_ms: u64) {
        record_terminal(&self.obs, response, latency_ms);
    }
}

/// TTFT 记在**第一个内容增量**上。
///
/// `Start` / `TextStart` 这类标记在首个 token 之前就到了，用它们计时量的是
/// 「连上了」，不是「出字了」。
fn is_content_delta(event: &AssistantMessageEvent) -> bool {
    matches!(
        event,
        AssistantMessageEvent::TextDelta { .. }
            | AssistantMessageEvent::ThinkingDelta { .. }
            | AssistantMessageEvent::ToolCallDelta { .. }
    )
}

/// 按最终响应记这一跳的账：响应带错误只记一次错误，成功才记 usage 和耗时。
///
/// 非流式收尾和转发流读到底后的收尾是同一笔账，挂在同一个入口上，
/// 两条路径才不会各写各的、把同一次调用数出两个结果。
/// 这一发调用是谁花的：任务、人、入口、会话、模型。全部来自请求头——调用点
/// 把它们盖在头上，送别处（代理）与记在这里读的是同一组值。
#[derive(Debug, Default, Clone)]
struct CallContext {
    actor: String,
    origin: String,
    owner: String,
    session: String,
    task: String,
    model: String,
    stage: String,
    prompt_manifest: Option<String>,
    /// The exact input this call sent, serialized once when the call is made.
    request_body: Option<String>,
    /// The call identity shared by its request row and terminal row.
    call_id: String,
    /// Request body pointer, stored once before the upstream call and reused by
    /// the terminal row so the bytes are not written twice.
    request_body_ref: Option<cog_core::BodyRef>,
}

fn call_context(options: &ChatOptions) -> CallContext {
    let get = |name: &str| options.headers.get(name).cloned().unwrap_or_default();
    CallContext {
        actor: get(cog_core::LLM_ACTOR_HEADER),
        origin: get(cog_core::LLM_ORIGIN_HEADER),
        owner: get(cog_core::LLM_OWNER_HEADER),
        session: get(cog_core::LLM_SESSION_HEADER),
        task: get(cog_core::LLM_TASK_HEADER),
        model: options.model.clone().unwrap_or_default(),
        stage: get(cog_core::LLM_STAGE_HEADER),
        prompt_manifest: None,
        request_body: None,
        call_id: String::new(),
        request_body_ref: None,
    }
}

fn ensure_call_id(ctx: &mut CallContext) {
    if ctx.call_id.is_empty() {
        let actor = if ctx.actor.is_empty() {
            "unknown"
        } else {
            ctx.actor.as_str()
        };
        ctx.call_id = format!(
            "{}:{}",
            actor,
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
    }
}

/// The input side of one call, as the event stream stores it.
fn request_body_json(messages: &[Message], options: &ChatOptions) -> Option<String> {
    serde_json::to_string(&serde_json::json!({
        "model": options.model,
        "messages": messages,
        "tools": options.tools,
        "response_format": matches!(options.response_format, cog_core::ResponseFormat::Json),
        "temperature": options.temperature,
        "max_tokens": options.max_tokens,
        "metadata": options.metadata,
        "session_id": options.session_id,
    }))
    .ok()
}

fn call_context_with_manifest(
    inner: &Arc<dyn LlmClient>,
    obs: &LlmObservable,
    messages: &[Message],
    options: &ChatOptions,
) -> CallContext {
    let mut ctx = call_context(options);
    ctx.request_body = request_body_json(messages, options);
    if obs.call_events().is_some() {
        ctx.prompt_manifest = inner.prompt_manifest_for(messages, options);
    }
    ctx
}

/// 把这一发的事实写成事件流上的一行，并在正文载体里存输入/输出原文。
///
/// 写在**流交回下游之前**：答复发了、事实还在队列里，进程死在两者之间就少一笔，
/// 而少一笔是所有读数一起偏一点、偏得没有痕迹的那种错。写不进去只告警——事件流
/// 的可用性不该把一次答复拖住。成功调用才更新“最近一次调用”映射；错误/失败调用
/// 只留事实，不让阶段索引指向它。
async fn append_call_row(
    obs: &LlmObservable,
    ctx: &CallContext,
    result: &str,
    response_text: Option<String>,
    usage: (u64, u64, u64, Option<u64>),
    latency_ms: u64,
    note_last: bool,
) {
    append_call_row_with_id(
        obs,
        ctx,
        &ctx.call_id,
        result,
        response_text,
        usage,
        Some(latency_ms),
        note_last,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn append_call_row_with_id(
    obs: &LlmObservable,
    ctx: &CallContext,
    call_id: &str,
    result: &str,
    response_text: Option<String>,
    usage: (u64, u64, u64, Option<u64>),
    latency_ms: Option<u64>,
    note_last: bool,
) {
    let Some(sink) = obs.call_events() else {
        return;
    };
    let actor = if ctx.actor.is_empty() {
        "unknown".to_string()
    } else {
        ctx.actor.clone()
    };
    let task_id = if ctx.task.is_empty() {
        None
    } else {
        Some(ctx.task.clone())
    };
    let request_text = ctx.request_body.clone();
    let mut call = cog_core::LlmCall {
        call_id: call_id.to_string(),
        upstream: "-".to_string(),
        api_style: "-".to_string(),
        model: if ctx.model.is_empty() {
            "-".to_string()
        } else {
            ctx.model.clone()
        },
        result: result.to_string(),
        input_tokens: usage.0,
        output_tokens: usage.1,
        cached_tokens: usage.2,
        cache_created_tokens: usage.3,
        origin: ctx.origin.clone(),
        owner: (!ctx.owner.is_empty()).then(|| ctx.owner.clone()),
        latency_ms,
        task_id: task_id.clone(),
        actor: actor.clone(),
        pace: None,
        cost_micros: None,
        price_book: None,
        session: (!ctx.session.is_empty()).then(|| ctx.session.clone()),
        batch_id: task_id.clone(),
        tokens_reasoning: None,
        refusal_kind: None,
        retry_after_secs: None,
        usage_outcome: None,
        estimated_input: None,
        refused_scope: None,
        finish_reason: None,
        ttft_ms: None,
        prompt_manifest: ctx.prompt_manifest.clone(),
        prompt_dropped: None,
        request_sha256: None,
        request_bytes: request_text.as_ref().map(|t| t.len() as u64),
        response_sha256: None,
        response_bytes: response_text.as_ref().map(|t| t.len() as u64),
        response_seen_bytes: response_text.as_ref().map(|t| t.len() as u64),
        request_body_oid: None,
        response_body_oid: None,
        stage: (!ctx.stage.is_empty()).then(|| ctx.stage.clone()),
        request_body: request_text.clone(),
        response_body: response_text.clone(),
        at: chrono::Utc::now(),
    };
    if let Some(body) = ctx.request_body_ref.as_ref() {
        call.request_body_oid = Some(body.oid);
        call.request_sha256 = Some(body.sha256.clone());
        call.request_bytes = Some(body.bytes);
    }
    if let Some(store) = obs.body_store() {
        if let (None, Some(bytes)) = (ctx.request_body_ref.as_ref(), request_text.as_deref()) {
            match cog_core::store_body(store.as_ref(), bytes.as_bytes()).await {
                Ok(body) => {
                    call.request_body_oid = Some(body.oid);
                    call.request_sha256 = Some(body.sha256);
                    call.request_bytes = Some(body.bytes);
                }
                Err(e) => {
                    tracing::warn!(error = %e, side = "request", "could not store call body in the body carrier")
                }
            }
        }
        if let Some(bytes) = response_text.as_deref() {
            match cog_core::store_body(store.as_ref(), bytes.as_bytes()).await {
                Ok(body) => {
                    call.response_body_oid = Some(body.oid);
                    call.response_sha256 = Some(body.sha256);
                    call.response_bytes = Some(body.bytes);
                    call.response_seen_bytes = Some(body.bytes);
                }
                Err(e) => {
                    tracing::warn!(error = %e, side = "response", "could not store call body in the body carrier")
                }
            }
        }
    }
    if let Err(e) = sink
        .append(cog_core::FactEvent::new(cog_core::EventPayload::LlmCall(
            call,
        )))
        .await
    {
        tracing::warn!(error = %e, "this call's row did not reach the event stream; the in-process counters still count it");
        return;
    }
    if note_last {
        obs.note_last_call(&actor, task_id.as_deref(), call_id);
    }
}

/// 上游调用之前先落一行请求事实：进程死在流里时，续跑仍能从事件流读到这次
/// 调用的身份、输入原文与发送时刻，而不是把这一发当成从未发生。
async fn append_request_row(obs: &LlmObservable, ctx: &CallContext) {
    let request_call_id = format!("{}:request", ctx.call_id);
    append_call_row_with_id(
        obs,
        ctx,
        &request_call_id,
        "pending",
        None,
        (0, 0, 0, None),
        None,
        false,
    )
    .await;
}

/// 在上游调用之前把请求正文存进载体并写下请求行。存储失败只告警，调用照发。
async fn persist_request_before_call(obs: &LlmObservable, ctx: &mut CallContext) {
    ensure_call_id(ctx);
    if ctx.request_body_ref.is_none() {
        if let (Some(store), Some(bytes)) = (obs.body_store(), ctx.request_body.as_deref()) {
            match cog_core::store_body(store.as_ref(), bytes.as_bytes()).await {
                Ok(body) => ctx.request_body_ref = Some(body),
                Err(e) => {
                    tracing::warn!(error = %e, "could not store the call request in the body carrier")
                }
            }
        }
    }
    append_request_row(obs, ctx).await;
}

/// Stop a task's agent loop before it spends another model call once the
/// canonical event stream says the task left Running.
async fn ensure_task_running(obs: &LlmObservable, ctx: &CallContext) -> SFResult<()> {
    if ctx.task.is_empty() {
        return Ok(());
    }
    let Some(events) = obs.call_events() else {
        return Ok(());
    };
    match events.task_is_running(&ctx.task).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(cog_core::SFError::Aborted),
        Err(e) => {
            tracing::warn!(task_id = %ctx.task, error = %e, "could not read task state before an LLM call; proceeding");
            Ok(())
        }
    }
}

/// 一次收到响应体的调用：成功记 `ok`，响应自带错误记 `error`。
async fn record_call_row(
    obs: &LlmObservable,
    ctx: &CallContext,
    response: &ChatResponse,
    latency_ms: u64,
) {
    let response_text = match serde_json::to_string(response) {
        Ok(text) => Some(text),
        Err(e) => {
            tracing::warn!(error = %e, "could not serialize a chat response for the call record");
            None
        }
    };
    let failed = response.error_message.is_some();
    append_call_row(
        obs,
        ctx,
        if failed { "error" } else { "ok" },
        response_text,
        (
            response.usage.input as u64,
            response.usage.output as u64,
            response.usage.cache_read as u64,
            (response.usage.cache_write > 0).then_some(response.usage.cache_write as u64),
        ),
        latency_ms,
        !failed,
    )
    .await;
}

/// 连响应流都没拿到的失败：输入与错误原文也落进 `llm_call`，不是只留在指标里。
async fn record_failure_row(
    obs: &LlmObservable,
    ctx: &CallContext,
    error: &cog_core::SFError,
    latency_ms: u64,
) {
    let response_text = match serde_json::to_string(
        &serde_json::json!({ "error": error.to_string() }),
    ) {
        Ok(text) => Some(text),
        Err(e) => {
            tracing::warn!(error = %e, "could not serialize a failed call's error for the call record");
            None
        }
    };
    append_call_row(
        obs,
        ctx,
        "error",
        response_text,
        (0, 0, 0, None),
        latency_ms,
        false,
    )
    .await;
}

fn record_terminal(obs: &LlmObservable, response: &ChatResponse, latency_ms: u64) {
    if response.error_message.is_some() {
        obs.record_error(CallFailure::InResponse);
    } else {
        obs.record_call(
            response.usage.input as u64,
            response.usage.output as u64,
            latency_ms,
        );
    }
}

/// 把内部流原样转发出去，途中记 TTFT，流结束时记这一跳的结果。
///
/// 流式调用的结果（含 usage）只有读到底才拿得到，而事件流是具体类型、没法在
/// 外面套一层返回同一类型的适配器，所以观测只能挂在转发路径上。下游把这层流
/// 丢掉时那一跳不记数：没有最终响应就分不出成功还是失败，少记一笔好过把
/// 「被放弃」报成一次错误。
fn observed_stream(
    stream: AssistantMessageEventStream,
    obs: Arc<LlmObservable>,
    ctx: CallContext,
    start: Instant,
) -> AssistantMessageEventStream {
    let (out, mut producer) = AssistantMessageEventStream::with_capacity(FORWARD_CAPACITY);
    tokio::spawn(async move {
        let mut stream = stream;
        let mut first_content_seen = false;
        while let Some(event) = stream.next().await {
            if !first_content_seen && is_content_delta(&event) {
                obs.record_ttft(start.elapsed().as_millis() as u64);
                first_content_seen = true;
            }
            if producer.push(event).await.is_err() {
                return;
            }
        }
        let response = stream.result().await;
        let latency_ms = start.elapsed().as_millis() as u64;
        record_terminal(&obs, &response, latency_ms);
        record_call_row(&obs, &ctx, &response, latency_ms).await;
        producer.end(response);
    });
    out
}

#[async_trait]
impl LlmClient for ObservedLlmClient {
    async fn chat_stream(
        &self,
        messages: &[Message],
        options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        let start = Instant::now();
        let mut ctx = call_context_with_manifest(&self.inner, &self.obs, messages, options);
        ensure_task_running(&self.obs, &ctx).await?;
        persist_request_before_call(&self.obs, &mut ctx).await;
        match self.inner.chat_stream(messages, options).await {
            Ok(stream) => Ok(observed_stream(stream, self.obs.clone(), ctx, start)),
            Err(e) => {
                // 连流都没拿到——上游在首字节之前就拒了，agent 的流量正是
                // 这个形态失败的。这一跳的失败面同时记指标与调用事实。
                self.obs.record_error(CallFailure::NoStream);
                record_failure_row(&self.obs, &ctx, &e, start.elapsed().as_millis() as u64).await;
                Err(e)
            }
        }
    }

    async fn complete_stream(
        &self,
        prompt: &str,
        options: &CompleteOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        let start = Instant::now();
        // `CompleteOptions` 不带身份：这一路写下的行只有模型，`actor` 记
        // `unknown`、没有批号——那是这条入口的事实，不替它编一个。
        let mut ctx = CallContext {
            model: options.model.clone().unwrap_or_default(),
            request_body: serde_json::to_string(&serde_json::json!({
                "model": options.model,
                "prompt": prompt,
            }))
            .ok(),
            ..Default::default()
        };
        persist_request_before_call(&self.obs, &mut ctx).await;
        match self.inner.complete_stream(prompt, options).await {
            Ok(stream) => Ok(observed_stream(stream, self.obs.clone(), ctx, start)),
            Err(e) => {
                self.obs.record_error(CallFailure::NoStream);
                record_failure_row(&self.obs, &ctx, &e, start.elapsed().as_millis() as u64).await;
                Err(e)
            }
        }
    }

    async fn chat(&self, messages: &[Message], options: &ChatOptions) -> SFResult<ChatResponse> {
        let start = Instant::now();
        let mut ctx = call_context_with_manifest(&self.inner, &self.obs, messages, options);
        ensure_task_running(&self.obs, &ctx).await?;
        persist_request_before_call(&self.obs, &mut ctx).await;
        match self.inner.chat(messages, options).await {
            Ok(response) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                self.record_response(&response, latency_ms);
                record_call_row(&self.obs, &ctx, &response, latency_ms).await;
                Ok(response)
            }
            Err(e) => {
                self.obs.record_error(CallFailure::NoStream);
                record_failure_row(&self.obs, &ctx, &e, start.elapsed().as_millis() as u64).await;
                Err(e)
            }
        }
    }

    async fn health_check(&self) -> bool {
        self.inner.health_check().await
    }

    fn prompt_manifest_for(&self, messages: &[Message], options: &ChatOptions) -> Option<String> {
        self.inner.prompt_manifest_for(messages, options)
    }

    fn last_call_id(&self, actor: &str, task_id: Option<&str>) -> Option<String> {
        self.obs.last_call_id(actor, task_id)
    }

    async fn latest_call(
        &self,
        actor: &str,
        task_id: Option<&str>,
    ) -> SFResult<Option<cog_core::LlmCall>> {
        match self.obs.call_events() {
            Some(events) => events.latest_llm_call(actor, task_id).await,
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{Observable, SFError, StopReason, Usage};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Outcome {
        /// 正常出字并给出 usage。
        Success,
        /// 流在首字节前以错误响应收尾。
        Refused,
        /// 连流都没拿到。
        ConnectFailure,
    }

    struct FakeClient {
        outcome: Outcome,
    }

    fn ok_response() -> ChatResponse {
        ChatResponse {
            usage: Usage {
                input: 5,
                output: 7,
                cache_read: 3,
                cache_write: 2,
                ..Usage::default()
            },
            stop_reason: StopReason::Stop,
            ..ChatResponse::default()
        }
    }

    fn refused_response() -> ChatResponse {
        ChatResponse {
            stop_reason: StopReason::Error,
            error_message: Some("API error (HTTP 403)".into()),
            ..ChatResponse::default()
        }
    }

    /// 事件流替身：把交给它的调用载荷记下来。
    #[derive(Default)]
    struct RecordingSink(std::sync::Mutex<Vec<cog_core::LlmCall>>);

    #[async_trait]
    impl cog_core::EventStore for RecordingSink {
        fn writer(&self) -> &str {
            "probe"
        }

        fn next_event_id(&self) -> String {
            format!("E{}", self.0.lock().unwrap().len())
        }

        async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
            if let cog_core::EventPayload::LlmCall(call) = event.payload {
                self.0.lock().unwrap().push(call);
            }
            Ok(())
        }
    }

    /// 正文载体替身：只记 oid 对应的字节。
    #[derive(Default)]
    struct RecordingBodies {
        next: std::sync::atomic::AtomicU32,
        rows: Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>>,
    }

    struct RecordingWriter {
        oid: u32,
        store: Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>>,
        buf: std::sync::Mutex<Vec<u8>>,
    }

    #[async_trait]
    impl cog_core::BodyWriter for RecordingWriter {
        async fn write(&self, chunk: &[u8]) -> SFResult<()> {
            self.buf.lock().unwrap().extend_from_slice(chunk);
            Ok(())
        }

        fn oid(&self) -> u32 {
            self.oid
        }

        async fn seal(&self) -> SFResult<(String, u64)> {
            let bytes = self.buf.lock().unwrap().clone();
            let len = bytes.len() as u64;
            self.store.lock().unwrap().insert(self.oid, bytes);
            Ok((format!("sha-{len}"), len))
        }

        async fn discard(&self) -> SFResult<()> {
            Ok(())
        }
    }

    #[async_trait]
    impl cog_core::BodyStore for RecordingBodies {
        async fn open(&self) -> SFResult<Box<dyn cog_core::BodyWriter>> {
            let oid = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(Box::new(RecordingWriter {
                oid,
                store: self.rows.clone(),
                buf: std::sync::Mutex::new(Vec::new()),
            }))
        }

        async fn read(&self, oid: u32) -> SFResult<Vec<u8>> {
            self.rows
                .lock()
                .unwrap()
                .get(&oid)
                .cloned()
                .ok_or_else(|| cog_core::SFError::Validation(format!("no recorded body {oid}")))
        }
    }

    /// 一发调用落一行，带触发它的任务、成本主体与用量；批号就是任务 id。
    /// 没有装配事件流时只留计数，不写行，也不报错。
    #[tokio::test]
    async fn a_client_call_leaves_a_row_with_its_task_and_actor() {
        let obs = Arc::new(LlmObservable::new());
        let sink = Arc::new(RecordingSink::default());
        let bodies = Arc::new(RecordingBodies::default());
        obs.attach_call_events(sink.clone());
        obs.attach_body_store(bodies.clone());
        let client = ObservedLlmClient::with_observable(
            Arc::new(FakeClient {
                outcome: Outcome::Success,
            }),
            obs,
        );
        let mut options = ChatOptions {
            model: Some("a-model".into()),
            ..Default::default()
        };
        options
            .headers
            .insert(cog_core::LLM_TASK_HEADER.to_string(), "t-1".into());
        options.headers.insert(
            cog_core::LLM_ACTOR_HEADER.to_string(),
            "agent:planner".into(),
        );
        client.chat(&[], &options).await.expect("the fake answers");

        let rows = sink.0.lock().unwrap();
        assert_eq!(rows.len(), 2, "请求行先落、终态行再落");
        assert_eq!(rows[0].result, "pending");
        assert!(rows[0].request_body_oid.is_some(), "请求先落盘");
        assert!(rows[0].response_body.is_none());
        let row = rows.iter().find(|r| r.result == "ok").expect("终态行");
        assert_eq!(row.task_id.as_deref(), Some("t-1"));
        assert_eq!(row.batch_id.as_deref(), Some("t-1"));
        assert_eq!(row.actor, "agent:planner");
        assert_eq!(row.model, "a-model");
        assert_eq!(row.input_tokens, 5);
        assert_eq!(row.cached_tokens, 3);
        assert_eq!(row.cache_created_tokens, Some(2));
        assert_eq!(row.prompt_manifest.as_deref(), Some("{\"segments\":[]}"));
        assert!(
            row.request_body.is_some() && row.response_body.is_some(),
            "输入与输出正文必须随这次调用一起落库"
        );
        assert!(row.request_body_oid.is_some() && row.response_body_oid.is_some());
        let stored = bodies.rows.lock().unwrap();
        assert_eq!(stored.len(), 2, "请求与响应各写一段正文");
        assert!(stored
            .values()
            .any(|bytes| String::from_utf8_lossy(bytes).contains("a-model")));
        // 正文不进事件载荷，只留指针与封口读数。
        let attrs = row.attributes();
        assert!(attrs.get("request_body").is_none());
        assert!(attrs.get("response_body").is_none());
        assert!(attrs.get("response_body_oid").is_some());
    }

    #[async_trait]
    impl LlmClient for FakeClient {
        async fn chat_stream(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            if self.outcome == Outcome::ConnectFailure {
                return Err(SFError::LLM(
                    "upstream refused before the first byte".into(),
                ));
            }
            let outcome = self.outcome;
            let (stream, mut producer) = AssistantMessageEventStream::with_capacity(4);
            tokio::spawn(async move {
                let _ = producer
                    .push(AssistantMessageEvent::Start {
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
                let response = if outcome == Outcome::Success {
                    let _ = producer
                        .push(AssistantMessageEvent::TextDelta {
                            content_index: 0,
                            delta: "hi".into(),
                            timestamp: chrono::Utc::now(),
                        })
                        .await;
                    ok_response()
                } else {
                    refused_response()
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

        async fn chat(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<ChatResponse> {
            if self.outcome == Outcome::ConnectFailure {
                return Err(SFError::LLM("upstream refused".into()));
            }
            Ok(if self.outcome == Outcome::Success {
                ok_response()
            } else {
                refused_response()
            })
        }

        async fn health_check(&self) -> bool {
            true
        }

        fn prompt_manifest_for(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> Option<String> {
            Some("{\"segments\":[]}".into())
        }
    }

    fn client(outcome: Outcome) -> (ObservedLlmClient, Arc<LlmObservable>) {
        let obs = Arc::new(LlmObservable::new());
        (
            ObservedLlmClient::with_observable(Arc::new(FakeClient { outcome }), obs.clone()),
            obs,
        )
    }

    async fn reading(obs: &LlmObservable, name: &str) -> Option<f64> {
        obs.collect_metrics("D9")
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.name == name)
            .map(|m| m.value)
    }

    /// 同一个名字下按 `reason` 取一格。名字本身不再唯一：失败的两个成因
    /// 是两条序列，只按名字取会稳定地读到排在前面的那一条。
    async fn failed(obs: &LlmObservable, reason: &str) -> Option<f64> {
        obs.collect_metrics("D9")
            .await
            .unwrap()
            .into_iter()
            .find(|m| {
                m.name == "llm_error_count"
                    && m.labels.get("reason").map(String::as_str) == Some(reason)
            })
            .map(|m| m.value)
    }

    /// 把流读到底，等观测那一跳收尾。
    async fn drain(stream: &mut AssistantMessageEventStream) {
        while stream.next().await.is_some() {}
    }

    #[tokio::test]
    async fn a_streamed_call_is_recorded_once_with_its_usage() {
        let (client, obs) = client(Outcome::Success);
        let mut stream = client
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        drain(&mut stream).await;

        assert_eq!(reading(&obs, "llm_call_count").await, Some(1.0));
        assert_eq!(reading(&obs, "llm_token_in").await, Some(5.0));
        assert_eq!(reading(&obs, "llm_token_out").await, Some(7.0));
        // 两个成因各是一条序列，成功的这一跳两条都在且都是 0——「量到零」
        // 与「没量」是两种读数，缺一条就等于这一段没被量过。
        assert_eq!(failed(&obs, "no_stream").await, Some(0.0));
        assert_eq!(failed(&obs, "in_response").await, Some(0.0));
        // 有内容增量才有 TTFT，且这两个读数只在 calls > 0 时发布。
        assert!(reading(&obs, "llm_avg_ttft_ms").await.is_some());
        assert!(reading(&obs, "llm_avg_latency_ms").await.is_some());
    }

    #[tokio::test]
    async fn a_refused_stream_counts_an_error_and_no_call() {
        let (client, obs) = client(Outcome::Refused);
        let mut stream = client
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        drain(&mut stream).await;

        // 流是拿到了的，错在答复本身：这一格记在 `in_response` 上。记成
        // `no_stream` 会把「模型返回了一个错误」读成「没走到模型」。
        assert_eq!(failed(&obs, "in_response").await, Some(1.0));
        assert_eq!(failed(&obs, "no_stream").await, Some(0.0));
        assert_eq!(reading(&obs, "llm_call_count").await, Some(0.0));
        assert_eq!(reading(&obs, "llm_token_in").await, Some(0.0));
        assert!(
            reading(&obs, "llm_avg_ttft_ms").await.is_none(),
            "没有内容增量就不该发布 TTFT"
        );
    }

    #[tokio::test]
    async fn a_connect_failure_before_the_first_byte_is_recorded() {
        let (client, obs) = client(Outcome::ConnectFailure);
        assert!(client
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .is_err());

        assert_eq!(failed(&obs, "no_stream").await, Some(1.0));
        assert_eq!(failed(&obs, "in_response").await, Some(0.0));
        assert_eq!(reading(&obs, "llm_call_count").await, Some(0.0));
    }

    #[tokio::test]
    async fn a_non_streaming_call_is_recorded_once() {
        let (client, obs) = client(Outcome::Success);
        client
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();

        assert_eq!(reading(&obs, "llm_call_count").await, Some(1.0));
        assert_eq!(reading(&obs, "llm_token_in").await, Some(5.0));
        assert_eq!(reading(&obs, "llm_token_out").await, Some(7.0));
    }

    /// 这一条钉的是**装配**：进程里那个客户端是 `ObservedLlmClient` 套在
    /// `RoutingProvider` 外面，四个读数必须在这层套法下动。分开测两层会漏掉
    /// 「每层各自都对、合起来没人记流式」——那正是线上读 0 的形状。
    #[tokio::test]
    async fn the_composed_client_records_a_streamed_call() {
        let backend = Arc::new(FakeClient {
            outcome: Outcome::Success,
        });
        let router = crate::RoutingProvider::new(vec![backend], 1, true, true);
        let obs = Arc::new(LlmObservable::new());
        let client = ObservedLlmClient::with_observable(Arc::new(router), obs.clone());

        let mut stream = client
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        drain(&mut stream).await;

        assert_eq!(reading(&obs, "llm_call_count").await, Some(1.0));
        assert_eq!(reading(&obs, "llm_token_in").await, Some(5.0));
        assert_eq!(reading(&obs, "llm_token_out").await, Some(7.0));
    }

    #[tokio::test]
    async fn a_failed_non_streaming_call_counts_an_error() {
        let (client, obs) = client(Outcome::ConnectFailure);
        assert!(client
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .is_err());

        assert_eq!(failed(&obs, "no_stream").await, Some(1.0));
        assert_eq!(failed(&obs, "in_response").await, Some(0.0));
        assert_eq!(reading(&obs, "llm_call_count").await, Some(0.0));
    }

    /// 两个成因加起来就是这一层失败的总数：分开记之后，「一共失败几次」仍
    /// 读得出来，且不会被两条序列各算一遍。
    #[tokio::test]
    async fn the_two_failure_shapes_add_up_to_every_failure() {
        let (stream_refused, stream_obs) = client(Outcome::Refused);
        let mut stream = stream_refused
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        drain(&mut stream).await;

        let (unreached, unreached_obs) = client(Outcome::ConnectFailure);
        assert!(unreached
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .is_err());

        assert_eq!(failed(&stream_obs, "in_response").await, Some(1.0));
        assert_eq!(failed(&unreached_obs, "no_stream").await, Some(1.0));
        // A call that never reached the model is not also an answer that
        // carried an error: the second count stays at zero.
        assert_eq!(failed(&unreached_obs, "in_response").await, Some(0.0));
        let published: f64 = unreached_obs
            .collect_metrics("D9")
            .await
            .unwrap()
            .into_iter()
            .filter(|m| m.name == "llm_error_count")
            .map(|m| m.value)
            .sum();
        assert_eq!(published, 1.0, "两条序列相加就是这一层的失败次数");
    }
    #[tokio::test]
    async fn a_call_that_failed_before_the_stream_leaves_a_call_fact_with_its_input() {
        let obs = Arc::new(LlmObservable::new());
        let sink = Arc::new(RecordingSink::default());
        let bodies = Arc::new(RecordingBodies::default());
        obs.attach_call_events(sink.clone());
        obs.attach_body_store(bodies.clone());
        let client = ObservedLlmClient::with_observable(
            Arc::new(FakeClient {
                outcome: Outcome::ConnectFailure,
            }),
            obs,
        );
        let options = ChatOptions {
            model: Some("a-model".into()),
            ..Default::default()
        };
        assert!(client
            .chat_stream(&[Message::user("hi")], &options)
            .await
            .is_err());
        let rows = sink.0.lock().unwrap();
        assert_eq!(rows.len(), 2, "请求行与失败终态行都在");
        assert_eq!(rows[0].result, "pending");
        let row = rows.iter().find(|r| r.result == "error").expect("失败行");
        assert!(row.request_body_oid.is_some());
        assert!(row.response_body_oid.is_some());
        assert_eq!(bodies.rows.lock().unwrap().len(), 2);
    }

    /// 请求行必须在上游调用**之前**已经落到事件流：上游调用里去看，
    /// 此时终态行还不存在，但请求行已经在了。
    struct OrderProbe {
        sink: Arc<RecordingSink>,
    }

    #[async_trait]
    impl LlmClient for OrderProbe {
        async fn chat_stream(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            unreachable!("order test uses chat")
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &CompleteOptions,
        ) -> SFResult<AssistantMessageEventStream> {
            unreachable!("order test uses chat")
        }

        async fn chat(
            &self,
            _messages: &[Message],
            _options: &ChatOptions,
        ) -> SFResult<ChatResponse> {
            let rows = self.sink.0.lock().unwrap();
            assert_eq!(
                rows.len(),
                1,
                "only the request row exists before the upstream answers"
            );
            assert_eq!(rows[0].result, "pending");
            Ok(ok_response())
        }

        async fn health_check(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn the_request_row_is_written_before_the_upstream_call() {
        let obs = Arc::new(LlmObservable::new());
        let sink = Arc::new(RecordingSink::default());
        obs.attach_call_events(sink.clone());
        let client =
            ObservedLlmClient::with_observable(Arc::new(OrderProbe { sink: sink.clone() }), obs);
        client
            .chat(&[Message::user("hi")], &ChatOptions::default())
            .await
            .expect("the probe answers");
        let rows = sink.0.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].result, "pending");
        assert_eq!(rows[1].result, "ok");
    }

    #[tokio::test]
    async fn a_refused_response_is_recorded_with_result_error() {
        let obs = Arc::new(LlmObservable::new());
        let sink = Arc::new(RecordingSink::default());
        let bodies = Arc::new(RecordingBodies::default());
        obs.attach_call_events(sink.clone());
        obs.attach_body_store(bodies);
        let client = ObservedLlmClient::with_observable(
            Arc::new(FakeClient {
                outcome: Outcome::Refused,
            }),
            obs,
        );
        let mut stream = client
            .chat_stream(&[Message::user("hi")], &ChatOptions::default())
            .await
            .unwrap();
        drain(&mut stream).await;
        let rows = sink.0.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].result, "pending");
        assert!(rows.iter().any(|r| r.result == "error"));
    }
}
