use async_trait::async_trait;
use cog_core::{
    AssistantMessageEvent, ContentBlock, Message, SFError, SFResult, StopReason, UpstreamFailure,
};
use futures::{AsyncBufReadExt, StreamExt, TryStreamExt};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

use super::LLMProvider;
use crate::{
    model::Model,
    utils::compat::{
        apply_openrouter_routing, apply_reasoning_effort, apply_vercel_routing,
        compat_from_options, MaxTokensField,
    },
};
use cog_core::{
    AssistantMessageEventProducer, AssistantMessageEventStream, ChatOptions, ChatResponse,
    CompleteOptions, ResponseFormat, Usage, DEFAULT_STREAM_CAPACITY,
};

/// The `api_style` word for the chat-completions face, and the endpoint a base
/// URL names on it.
///
/// It is a routing key, not a label: a backend config, a pool entry, an inbound
/// request and the gateway's protocol adapter all name a face, and the
/// dispatcher picks the provider by comparing words. Spelled out at each of
/// those sites, one renamed copy turns the default style into a face nothing
/// recognizes — the entry falls through to whichever branch is the catch-all,
/// and nothing reports a mismatch. The word and the path rule therefore live in
/// the contract layer, and both sides read the same copy.
use cog_core::chat_completions_url;

/// Per-index accumulator for a streaming tool call. OpenAI-compatible SSE
/// deltas carry an explicit `index` because one turn can contain several
/// parallel tool calls; chunks for distinct calls must never share a buffer.
struct ToolCallAcc {
    id: String,
    name: String,
    args: String,
    content_pos: usize,
}

/// Parse streamed tool-call arguments into a JSON object. Upstreams
/// occasionally emit recoverable-but-invalid shapes: a JSON-encoded string
/// wrapping the object, or several objects concatenated together. A bare
/// `Value::String` must never reach the wire — strict providers reject the
/// next turn with 400 InvalidParameter when a historical tool_call carries
/// non-object arguments.
fn parse_tool_arguments(raw: &str) -> serde_json::Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return serde_json::json!({});
    }
    let mut candidates: Vec<String> = vec![trimmed.to_string()];
    if let Ok(serde_json::Value::String(inner)) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        candidates.push(inner);
    }
    for candidate in &candidates {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(candidate) {
            if v.is_object() {
                return v;
            }
        }
        if let Some(v) = first_balanced_json_object(candidate) {
            return v;
        }
    }
    serde_json::json!({})
}

/// Extract the first balanced `{...}` object from a string that may contain
/// trailing junk (e.g. two concatenated objects).
fn first_balanced_json_object(text: &str) -> Option<serde_json::Value> {
    let start = text.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for (i, ch) in text[start..].char_indices() {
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
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let span = &text[start..start + i + ch.len_utf8()];
                    return cog_core::logged_ok!(serde_json::from_str(span));
                }
            }
            _ => {}
        }
    }
    None
}

/// Normalize an already-parsed tool-call argument value into a JSON object so
/// historical assistant tool_calls are always wire-valid.
pub(crate) fn sanitize_tool_arguments(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(_) => value.clone(),
        serde_json::Value::String(s) => parse_tool_arguments(s),
        _ => serde_json::json!({}),
    }
}

/// Finalize a tool call block by parsing accumulated JSON arguments.
pub(crate) fn finalize_tool_call(block: &mut ContentBlock, buffer: &str) {
    if let ContentBlock::ToolCall {
        ref mut arguments, ..
    } = block
    {
        if !buffer.is_empty() {
            *arguments = parse_tool_arguments(buffer);
        }
    }
}

/// Fallback for upstreams that emit tool calls as a text protocol
/// (`{"action":"tool_calls","calls":[{"name":..., "arguments":...}]}`) inside
/// the assistant content instead of native `tool_calls` deltas. Without this
/// the payload is treated as final text, no tool ever executes, and agentic
/// loops burn tokens retrying an empty generation. Returns the residual text
/// surrounding the payload plus the parsed tool calls, or None when the text
/// carries no such payload.
fn extract_text_tool_calls(text: &str) -> Option<(String, Vec<ContentBlock>)> {
    let trimmed = text.trim();
    if !trimmed.contains("tool_calls") {
        return None;
    }
    // Candidate JSON spans: the whole text, plus balanced `{...}` spans for
    // prose-wrapped payloads. Cap candidates so pathological text stays cheap.
    let mut spans: Vec<&str> = vec![trimmed];
    let mut in_string = false;
    let mut escape = false;
    let mut depth = 0usize;
    let mut span_start: Option<usize> = None;
    for (i, ch) in trimmed.char_indices() {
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
            '{' => {
                if depth == 0 {
                    span_start = Some(i);
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some(start) = span_start.take() {
                        let span = &trimmed[start..=i];
                        if span != trimmed && spans.len() < 8 {
                            spans.push(span);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for span in spans {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(span) else {
            continue;
        };
        if v.get("action").and_then(|a| a.as_str()) != Some("tool_calls") {
            continue;
        }
        let Some(calls) = v.get("calls").and_then(|c| c.as_array()) else {
            continue;
        };
        let mut blocks = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            let Some(name) = call.get("name").and_then(|n| n.as_str()) else {
                continue;
            };
            // `arguments` arrives as an object on some upstreams and as a
            // JSON-encoded string on others; normalize to a Value.
            let arguments = match call.get("arguments") {
                Some(serde_json::Value::String(s)) => parse_tool_arguments(s),
                Some(other) => sanitize_tool_arguments(other),
                None => serde_json::json!({}),
            };
            blocks.push(ContentBlock::tool_call(
                format!("textcall-{i}"),
                name,
                arguments,
            ));
        }
        if blocks.is_empty() {
            continue;
        }
        let residual = if span == trimmed {
            String::new()
        } else {
            match (trimmed.find(span), span.len()) {
                (Some(start), len) => {
                    let before = trimmed[..start].trim();
                    let after = trimmed[start + len..].trim();
                    match (before.is_empty(), after.is_empty()) {
                        (true, true) => String::new(),
                        (false, true) => before.to_string(),
                        (true, false) => after.to_string(),
                        (false, false) => format!("{before}\n{after}"),
                    }
                }
                _ => String::new(),
            }
        };
        return Some((residual, blocks));
    }
    None
}

pub struct OpenAIProvider {
    client: Option<Arc<dyn cog_core::HttpClient>>,
    model: Model,
    api_key: String,
    stream_capacity: usize,
}

impl OpenAIProvider {
    pub fn new(model: Model, api_key: impl Into<String>) -> Self {
        Self {
            client: None,
            model,
            api_key: api_key.into(),
            stream_capacity: DEFAULT_STREAM_CAPACITY,
        }
    }

    pub fn with_stream_capacity(mut self, capacity: usize) -> Self {
        self.stream_capacity = capacity;
        self
    }

    pub fn with_client(mut self, client: Arc<dyn cog_core::HttpClient>) -> Self {
        self.client = Some(client);
        self
    }

    fn build_request_body(&self, messages: &[Message], options: &ChatOptions) -> serde_json::Value {
        let compat = compat_from_options(options, &self.model.base_url);
        // Wire-validity guard at the protocol edge: context trimming or
        // snapshot restore can leave orphan tool calls/results that strict
        // providers reject with a 400; repair here and warn so the producing
        // bug stays visible in logs.
        let (messages, repair) = cog_core::enforce_tool_chain_validity(messages);
        if !repair.is_clean() {
            tracing::warn!(
                stripped_assistants = repair.stripped_assistants,
                dropped_tool_results = repair.dropped_tool_results,
                reordered_tool_results = repair.reordered_tool_results,
                "outgoing LLM request had orphan tool calls/results; repaired at protocol edge"
            );
        }

        let mut msgs: Vec<serde_json::Value> = Vec::new();
        let mut prev_was_tool_result = false;

        for msg in &messages {
            // If previous message was a tool result and this is a user/system message,
            // some providers require an assistant message in between.
            if compat.requires_assistant_after_tool_result
                && prev_was_tool_result
                && matches!(msg, Message::User { .. } | Message::System { .. })
            {
                msgs.push(json!({"role": "assistant", "content": ""}));
            }
            prev_was_tool_result = matches!(msg, Message::ToolResult { .. });

            let json_msg = match msg {
                Message::System { content, .. } => {
                    let role = if compat.supports_developer_role {
                        "developer"
                    } else {
                        "system"
                    };
                    json!({"role": role, "content": content})
                }
                Message::User { content, .. } => json!({
                    "role": "user",
                    "content": super::media::openai_content(content, &self.model)
                }),
                Message::Assistant { content, .. } => {
                    let text: String = content
                        .iter()
                        .filter_map(|b| {
                            if b.is_text() {
                                b.as_text()
                            } else if b.is_thinking() && compat.requires_thinking_as_text {
                                b.as_thinking()
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("");
                    let mut m = json!({"role": "assistant", "content": text});
                    // OpenAI-compatible reasoning models require the thinking
                    // text of a historical assistant message (especially one
                    // that carried tool_calls) to be passed back verbatim as
                    // `reasoning_content`; without it the upstream rejects the
                    // next request with 400.
                    let reasoning: String = content
                        .iter()
                        .filter_map(|b| b.as_thinking())
                        .collect::<Vec<_>>()
                        .join("");
                    if !reasoning.is_empty() {
                        m["reasoning_content"] = json!(reasoning);
                    }
                    // Tool calls must accompany the assistant message on the wire:
                    // strict providers (Kimi/OpenAI) reject any later role:"tool"
                    // message whose tool_call_id was never declared here.
                    let calls = msg.tool_calls();
                    if !calls.is_empty() {
                        m["tool_calls"] = calls
                            .iter()
                            .map(|c| {
                                json!({
                                    "id": c.id,
                                    "type": "function",
                                    "function": {
                                        "name": c.name,
                                        "arguments": sanitize_tool_arguments(&c.arguments).to_string(),
                                    }
                                })
                            })
                            .collect();
                    }
                    m
                }
                Message::ToolResult {
                    tool_call_id,
                    tool_name,
                    content,
                    ..
                } => {
                    let text: String = content
                        .iter()
                        .filter_map(|b| b.as_text())
                        .collect::<Vec<_>>()
                        .join("");
                    let mut m = json!({
                        "role": "tool",
                        "tool_call_id": tool_call_id,
                        "content": text,
                    });
                    if compat.requires_tool_result_name {
                        m["name"] = json!(tool_name);
                    }
                    m
                }
            };
            msgs.push(json_msg);
        }

        let mut body = json!({
            "model": options.model.as_ref().unwrap_or(&self.model.id),
            "messages": msgs,
            "stream": true,
        });

        if compat.supports_usage_in_streaming {
            body["stream_options"] = json!({ "include_usage": true });
        }

        if let Some(temp) = options.temperature {
            // Some reasoning models (e.g. Kimi k2.6) only accept temperature=1.0.
            let effective_temp = if compat.requires_temperature_one {
                1.0
            } else {
                temp
            };
            body["temperature"] = json!(effective_temp);
        }
        if let Some(max) = options.max_tokens {
            match compat.max_tokens_field {
                MaxTokensField::MaxCompletionTokens => {
                    body["max_completion_tokens"] = json!(max);
                }
                MaxTokensField::MaxTokens => {
                    body["max_tokens"] = json!(max);
                }
            }
        }
        if let Some(tools) = &options.tools {
            let tool_defs: Vec<_> = tools
                .iter()
                .map(|t| {
                    let mut func = json!({
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    });
                    if compat.supports_strict_mode {
                        func["strict"] = json!(true);
                    }
                    json!({
                        "type": "function",
                        "function": func,
                    })
                })
                .collect();
            body["tools"] = json!(tool_defs);
        }
        if options.response_format == ResponseFormat::Json {
            body["response_format"] = json!({"type": "json_object"});
        }

        if compat.supports_reasoning_effort {
            apply_reasoning_effort(
                &mut body,
                options.reasoning,
                compat.thinking_format,
                &compat.reasoning_effort_map,
            );
        }

        if let Some(ref routing) = compat.openrouter_routing {
            apply_openrouter_routing(&mut body, routing);
        }
        if let Some(ref routing) = compat.vercel_gateway_routing {
            apply_vercel_routing(&mut body, routing);
        }

        if compat.zai_tool_stream {
            body["tool_stream"] = json!(true);
        }

        body
    }
}

#[async_trait]
impl LLMProvider for OpenAIProvider {
    fn prompt_manifest_for(&self, messages: &[Message], options: &ChatOptions) -> Option<String> {
        let mut body = self.build_request_body(messages, options);
        if let Some(ref on_payload) = options.on_payload {
            let model_info = cog_core::LlmModelInfo {
                id: self.model.id.clone(),
                name: self.model.name.clone(),
                provider: self.model.provider.to_string(),
                base_url: self.model.base_url.clone(),
            };
            body = on_payload(body, &model_info).ok()?;
        }
        cog_core::prompt_manifest(&serde_json::to_vec(&body).ok()?)
    }

    async fn chat_stream(
        &self,
        messages: &[Message],
        options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        let (stream, mut producer) =
            AssistantMessageEventStream::with_capacity(self.stream_capacity);
        let model = self.model.clone();
        let api_key = self.api_key.clone();
        let client = self
            .client
            .clone()
            .ok_or_else(|| SFError::Agent("OpenAIProvider: no HttpClient configured".into()))?;
        let headers = crate::origin::outbound_headers(options);
        let body = self.build_request_body(messages, options);
        let abort_signal = options.abort_signal.clone();

        // Apply on_payload hook if provided
        let body = if let Some(ref on_payload) = options.on_payload {
            let model_info = cog_core::LlmModelInfo {
                id: model.id.clone(),
                name: model.name.clone(),
                provider: model.provider.to_string(),
                base_url: model.base_url.clone(),
            };
            match on_payload(body, &model_info) {
                Ok(modified) => modified,
                Err(e) => {
                    let response = ChatResponse {
                        stop_reason: StopReason::Error,
                        error_message: Some(format!("on_payload hook error: {}", e)),
                        ..Default::default()
                    };
                    producer.end(response);
                    return Ok(stream);
                }
            }
        } else {
            body
        };

        let url = chat_completions_url(&model.base_url);
        let raw_logger = options.raw_logger.clone();

        tokio::spawn(async move {
            // Log outbound request
            if let Some(ref logger) = raw_logger {
                let record = cog_core::RawRecord {
                    meta: cog_core::RawMeta {
                        version: "1.0".into(),
                        stream: "llm_raw".into(),
                        recorded_at: chrono::Utc::now(),
                        recorded_by: "sf-llm".into(),
                        sequence: 0,
                        trace_id: uuid::Uuid::new_v4().to_string(),
                        span_id: None,
                    },
                    context: cog_core::RawContext::default(),
                    payload: cog_core::RawPayload {
                        direction: "outbound".into(),
                        transport: "openai".into(),
                        format: Some("json".into()),
                        raw: body.clone(),
                    },
                };
                if let Err(e) = logger.write(record).await {
                    tracing::warn!("RawLogger write failed (llm_raw outbound): {}", e);
                }
            }

            let mut response = ChatResponse {
                content: Vec::new(),
                api: "openai-completions".into(),
                provider: model.provider.to_string(),
                model: model.id.clone(),
                response_id: None,
                usage: Usage::default(),
                stop_reason: StopReason::Stop,
                error_message: None,
                upstream_failure: None,
                retry_after_secs: None,
                timestamp: chrono::Utc::now(),
            };
            let start = std::time::Instant::now();

            if producer
                .push(AssistantMessageEvent::Start {
                    timestamp: chrono::Utc::now(),
                })
                .await
                .is_err()
            {
                return;
            }

            // kimi-k2.6 and other reasoning models can stream for 90-120 s per
            // turn. The client is the streaming one (`StreamingHttpClient`): it
            // sets no overall deadline, only the configured connect timeout, so
            // the stream is not cut off mid-turn.
            let mut req = cog_core::HttpRequest::post(&url)
                .header("Authorization", format!("Bearer {}", api_key))
                .header("Content-Type", cog_core::CONTENT_TYPE_JSON)
                .json(&body)
                .map_err(|e| SFError::Agent(format!("JSON serialization failed: {}", e)))
                .unwrap();

            for (key, value) in &headers {
                req = req.header(key, value);
            }

            tracing::info!(provider = "openai", url = %url, model = %model.id, "OpenAIProvider executing stream request");
            let http_response = match client.execute_stream(req).await {
                Ok(r) => {
                    // 拿到响应不等于成功：状态码还没看。措辞只陈述已确证的事实
                    // ——早先这里写 "succeeded"，于是 503/429 被逐条记成成功，
                    // 读日志的人看到的是"请求都成功了"，正是故障最严重时的读数。
                    tracing::info!(
                        provider = "openai",
                        status = r.status,
                        "OpenAIProvider received stream response"
                    );
                    r
                }
                Err(e) => {
                    tracing::warn!(provider = "openai", error = %e, "OpenAIProvider stream request failed");
                    response.stop_reason = StopReason::Error;
                    // 没有拿到任何状态码：连接、DNS、超时。这一档只能归传输层，
                    // 不能凭错误文本去猜是不是配额。
                    response.upstream_failure = Some(UpstreamFailure::Transport);
                    response.error_message = Some(format!("HTTP error: {}", e));
                    if producer
                        .push(AssistantMessageEvent::Error {
                            reason: StopReason::Error,
                            error: Message::assistant_text(
                                response.error_message.clone().unwrap_or_default(),
                            ),
                            timestamp: chrono::Utc::now(),
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    producer.end(response);
                    return;
                }
            };

            if !http_response.is_success() {
                let status = http_response.status;
                // 上游明说的等待时长要在读掉响应体之前取出来：头与体一起被
                // 消费，先取则留着，后取就只剩空表。
                response.retry_after_secs = cog_core::retry_after_hint(&http_response.headers);
                let declared_cause = cog_core::declared_upstream_cause(&http_response.headers);
                let text = http_response.drain_text().await;
                response.stop_reason = StopReason::Error;
                // 状态码是这次失败的**类型**，文本只是它的措辞。留在这里，
                // 下游的故障转移与退避就不必再去猜上游用了哪些词。
                response.upstream_failure =
                    Some(declared_cause.unwrap_or_else(|| UpstreamFailure::from_status(status)));
                response.error_message = Some(format!("API error (HTTP {status}): {text}"));
                if producer
                    .push(AssistantMessageEvent::Error {
                        reason: StopReason::Error,
                        error: Message::assistant_text(
                            response.error_message.clone().unwrap_or_default(),
                        ),
                        timestamp: chrono::Utc::now(),
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                producer.end(response);
                return;
            }

            let bytes_stream = http_response.stream;
            let lines = bytes_stream
                .map_err(std::io::Error::other)
                .into_async_read();
            let lines = futures::io::BufReader::new(lines).lines();
            futures::pin_mut!(lines);

            let mut current_block: Option<ContentBlock> = None;
            let mut tool_accs: std::collections::BTreeMap<u64, ToolCallAcc> =
                std::collections::BTreeMap::new();
            let mut active_tool_index: Option<u64> = None;

            // Some providers (e.g. kimi-k2.6 under high load) open the SSE stream
            // but then stall without sending data. What is measured here is the
            // **gap between events**, not the length of the stream: a stream that
            // keeps emitting is working however long it has been going, and the
            // old total cap threw such a stream away at the ten-minute mark along
            // with everything it had already produced. The gap before the first
            // event is the wider one, because a long reasoning window is an
            // upstream thinking rather than an upstream stuck.
            let mut event_timeout = crate::provider::STREAM_FIRST_EVENT_GAP;
            let mut first_event_logged = false;

            'stream: loop {
                let timeout = event_timeout.max(Duration::from_secs(1));

                tracing::debug!(
                    provider = "openai",
                    model = %model.id,
                    timeout_secs = timeout.as_secs(),
                    "awaiting next SSE event"
                );

                // wall: 等=上游 SSE 的下一个事件 / 等不到=这一跳按失败收尾 / 续跑=能，新开一次上游调用
                let line = match tokio::time::timeout(timeout, lines.try_next()).await {
                    Ok(Ok(Some(line))) => line,
                    Ok(Ok(None)) => {
                        tracing::debug!(provider = "openai", model = %model.id, "SSE stream closed by provider");
                        break;
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(provider = "openai", model = %model.id, error = %e, "SSE stream read error");
                        response.stop_reason = StopReason::Error;
                        response.error_message = Some(format!("SSE stream read error: {}", e));
                        break;
                    }
                    Err(_) => {
                        tracing::warn!(
                            provider = "openai",
                            model = %model.id,
                            timeout_secs = timeout.as_secs(),
                            "SSE stream timed out waiting for next event"
                        );
                        response.stop_reason = StopReason::Error;
                        response.error_message = Some(format!(
                            "SSE stream timed out after {}s with no events",
                            timeout.as_secs()
                        ));
                        break;
                    }
                };

                if !first_event_logged {
                    tracing::info!(
                        provider = "openai",
                        model = %model.id,
                        "OpenAIProvider SSE stream received first event"
                    );
                    first_event_logged = true;
                    // After the first event we can use a stricter per-event
                    // timeout to detect mid-stream stalls.
                    event_timeout = crate::provider::STREAM_EVENT_TIMEOUT;
                }

                let line = line.trim();
                // SSE 规范里 data 后的空格可选（有实现发 `data:{`）
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim_start();
                if data == "[DONE]" {
                    break;
                }

                let json: serde_json::Value = match serde_json::from_str(data) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                // Extract response ID
                if response.response_id.is_none() {
                    if let Some(id) = json.get("id").and_then(|v| v.as_str()) {
                        response.response_id = Some(id.to_string());
                    }
                }

                // Extract usage
                if let Some(usage) = json.get("usage") {
                    let prompt = usage
                        .get("prompt_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    let completion = usage
                        .get("completion_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    let total = usage
                        .get("total_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as u32;
                    response.usage.input = prompt;
                    response.usage.output = completion;
                    response.usage.total_tokens = total;
                    let cached =
                        usage
                            .get("cached_tokens")
                            .and_then(|v| v.as_u64())
                            .or_else(|| {
                                usage
                                    .pointer("/prompt_tokens_details/cached_tokens")
                                    .and_then(|v| v.as_u64())
                            });
                    if let Some(cached) = cached {
                        response.usage.cache_read = cached as u32;
                    }
                }

                // Extract choice delta
                let choice = json
                    .get("choices")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first());
                if let Some(choice) = choice {
                    // Handle finish_reason
                    if let Some(finish) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                        let (stop_reason, error_msg) = map_stop_reason(finish);
                        response.stop_reason = stop_reason;
                        if let Some(msg) = error_msg {
                            response.error_message = Some(msg);
                        }
                    }

                    if let Some(delta) = choice.get("delta") {
                        // Text content
                        if let Some(content) = delta.get("content").and_then(|v| v.as_str()) {
                            if !content.is_empty() {
                                let idx = response.content.len();
                                if current_block.as_ref().is_none_or(|b| !b.is_text()) {
                                    // Finish previous block if exists
                                    if let Some(ref mut block) = current_block {
                                        if block.is_tool_call() {
                                            if let Some(active) = active_tool_index {
                                                if let Some(acc) = tool_accs.get(&active) {
                                                    if let Some(b) =
                                                        response.content.get_mut(acc.content_pos)
                                                    {
                                                        finalize_tool_call(b, &acc.args);
                                                    }
                                                    block.clone_from(
                                                        &response.content[acc.content_pos],
                                                    );
                                                }
                                            }
                                            active_tool_index = None;
                                        }
                                        let prev_idx = idx.saturating_sub(1);
                                        finish_block(block, prev_idx, &producer).await;
                                    }
                                    current_block = Some(ContentBlock::text(content));
                                    response.content.push(current_block.clone().unwrap());
                                    if producer
                                        .push(AssistantMessageEvent::TextStart {
                                            content_index: idx,
                                            timestamp: chrono::Utc::now(),
                                        })
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                } else if let Some(ref mut block) = current_block {
                                    block.append_text(content);
                                    if let Some(last) = response.content.last_mut() {
                                        *last = block.clone();
                                    }
                                }
                                if producer
                                    .push(AssistantMessageEvent::TextDelta {
                                        content_index: idx,
                                        delta: content.to_string(),
                                        timestamp: chrono::Utc::now(),
                                    })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }

                        // Reasoning/thinking content
                        let reasoning_fields = ["reasoning_content", "reasoning", "reasoning_text"];
                        for field in &reasoning_fields {
                            if let Some(reasoning) = delta.get(field).and_then(|v| v.as_str()) {
                                if !reasoning.is_empty() {
                                    let idx = response.content.len();
                                    if current_block.as_ref().is_none_or(|b| !b.is_thinking()) {
                                        if let Some(ref mut block) = current_block {
                                            if block.is_tool_call() {
                                                if let Some(active) = active_tool_index {
                                                    if let Some(acc) = tool_accs.get(&active) {
                                                        if let Some(b) = response
                                                            .content
                                                            .get_mut(acc.content_pos)
                                                        {
                                                            finalize_tool_call(b, &acc.args);
                                                        }
                                                        block.clone_from(
                                                            &response.content[acc.content_pos],
                                                        );
                                                    }
                                                }
                                                active_tool_index = None;
                                            }
                                            let prev_idx = idx.saturating_sub(1);
                                            finish_block(block, prev_idx, &producer).await;
                                        }
                                        current_block = Some(ContentBlock::thinking(reasoning));
                                        response.content.push(current_block.clone().unwrap());
                                        if producer
                                            .push(AssistantMessageEvent::ThinkingStart {
                                                content_index: idx,
                                                timestamp: chrono::Utc::now(),
                                            })
                                            .await
                                            .is_err()
                                        {
                                            break;
                                        }
                                    } else if let Some(ref mut block) = current_block {
                                        block.append_thinking(reasoning);
                                        if let Some(last) = response.content.last_mut() {
                                            *last = block.clone();
                                        }
                                    }
                                    if producer
                                        .push(AssistantMessageEvent::ThinkingDelta {
                                            content_index: idx,
                                            delta: reasoning.to_string(),
                                            timestamp: chrono::Utc::now(),
                                        })
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                    break; // Only use first non-empty reasoning field
                                }
                            }
                        }

                        // Tool calls
                        if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array())
                        {
                            for tool_call in tool_calls {
                                let tc_index =
                                    tool_call.get("index").and_then(|v| v.as_u64()).unwrap_or(0);
                                let id = tool_call
                                    .get("id")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let name = tool_call
                                    .get("function")
                                    .and_then(|f| f.get("name"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let args_chunk = tool_call
                                    .get("function")
                                    .and_then(|f| f.get("arguments"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");

                                if active_tool_index != Some(tc_index) {
                                    // Switching to another parallel tool call: finalize
                                    // the previous call, finish any open text/thinking
                                    // block, and open the new call.
                                    if let Some(prev) = active_tool_index {
                                        if let Some(acc) = tool_accs.get(&prev) {
                                            if let Some(b) =
                                                response.content.get_mut(acc.content_pos)
                                            {
                                                finalize_tool_call(b, &acc.args);
                                            }
                                            let block = response.content[acc.content_pos].clone();
                                            finish_block(&block, acc.content_pos, &producer).await;
                                        }
                                    } else if let Some(block) = current_block.take() {
                                        let prev_idx = response.content.len().saturating_sub(1);
                                        finish_block(&block, prev_idx, &producer).await;
                                    }
                                    active_tool_index = Some(tc_index);
                                    current_block = None;
                                    if let std::collections::btree_map::Entry::Vacant(entry) =
                                        tool_accs.entry(tc_index)
                                    {
                                        let content_pos = response.content.len();
                                        let init_id = if id.is_empty() {
                                            "pending".to_string()
                                        } else {
                                            id.to_string()
                                        };
                                        let init_name = if name.is_empty() {
                                            "pending".to_string()
                                        } else {
                                            name.to_string()
                                        };
                                        let block = ContentBlock::tool_call(
                                            init_id.clone(),
                                            init_name.clone(),
                                            serde_json::Value::Object(Default::default()),
                                        );
                                        entry.insert(ToolCallAcc {
                                            id: init_id,
                                            name: init_name,
                                            args: String::new(),
                                            content_pos,
                                        });
                                        response.content.push(block);
                                        if producer
                                            .push(AssistantMessageEvent::ToolCallStart {
                                                content_index: content_pos,
                                                timestamp: chrono::Utc::now(),
                                            })
                                            .await
                                            .is_err()
                                        {
                                            break 'stream;
                                        }
                                    }
                                }
                                let acc = tool_accs.get_mut(&tc_index).expect("inserted above");
                                if !id.is_empty() {
                                    acc.id = id;
                                }
                                if !name.is_empty() {
                                    acc.name = name;
                                }
                                if !args_chunk.is_empty() {
                                    acc.args.push_str(args_chunk);
                                }
                                let content_pos = acc.content_pos;
                                current_block = Some(response.content[content_pos].clone());
                                if producer
                                    .push(AssistantMessageEvent::ToolCallDelta {
                                        content_index: content_pos,
                                        delta: args_chunk.to_string(),
                                        timestamp: chrono::Utc::now(),
                                    })
                                    .await
                                    .is_err()
                                {
                                    break 'stream;
                                }
                            }
                        }
                    }
                }

                // Check abort signal
                if let Some(ref signal) = abort_signal {
                    if signal.load(std::sync::atomic::Ordering::Relaxed) {
                        response.stop_reason = StopReason::Aborted;
                        break;
                    }
                }
            }

            // Materialize every streamed tool call into its placeholder block.
            for acc in tool_accs.values() {
                if let Some(b) = response.content.get_mut(acc.content_pos) {
                    finalize_tool_call(b, &acc.args);
                    if let ContentBlock::ToolCall {
                        ref mut id,
                        ref mut name,
                        ..
                    } = b
                    {
                        *id = acc.id.clone();
                        *name = acc.name.clone();
                    }
                }
            }
            // Finish the still-open block: the active tool call, or the last
            // text/thinking block. Earlier parallel calls already emitted
            // ToolCallEnd when the stream switched index away from them.
            if let Some(active) = active_tool_index {
                if let Some(acc) = tool_accs.get(&active) {
                    let block = response.content[acc.content_pos].clone();
                    finish_block(&block, acc.content_pos, &producer).await;
                }
            } else if let Some(block) = current_block.take() {
                if let Some(last) = response.content.last_mut() {
                    *last = block.clone();
                }
                let idx = response.content.len().saturating_sub(1);
                finish_block(&block, idx, &producer).await;
            }

            // Text-protocol tool-call fallback: some upstreams emit
            // `{"action":"tool_calls","calls":[...]}` as assistant text instead
            // of native tool_calls deltas. Convert it so the runtime executes
            // the tools instead of treating the payload as final output.
            if !matches!(
                response.stop_reason,
                StopReason::Error | StopReason::Aborted
            ) && !response.content.iter().any(|b| b.is_tool_call())
            {
                let combined: String = response
                    .content
                    .iter()
                    .filter_map(|b| b.as_text())
                    .collect();
                if let Some((residual, calls)) = extract_text_tool_calls(&combined) {
                    tracing::warn!(
                        provider = "openai",
                        model = %model.id,
                        calls = calls.len(),
                        "Converted text-protocol tool_calls payload into tool call blocks"
                    );
                    let mut rebuilt: Vec<ContentBlock> = response
                        .content
                        .iter()
                        .filter(|b| !b.is_text())
                        .cloned()
                        .collect();
                    if !residual.is_empty() {
                        rebuilt.push(ContentBlock::text(residual));
                    }
                    rebuilt.extend(calls);
                    response.content = rebuilt;
                    response.stop_reason = StopReason::ToolUse;
                }
            }

            // Calculate cost from usage and model cost metadata
            if response.usage.total_tokens > 0
                || response.usage.input > 0
                || response.usage.output > 0
            {
                response.usage.cost = crate::model::calculate_cost(&model, &response.usage);
            }

            tracing::info!(
                provider = "openai",
                model = %model.id,
                elapsed_ms = %start.elapsed().as_millis(),
                tokens_in = %response.usage.input,
                tokens_out = %response.usage.output,
                "OpenAIProvider stream finished"
            );

            if response.stop_reason == StopReason::Aborted {
                let _ = producer
                    .push(AssistantMessageEvent::Error {
                        reason: StopReason::Aborted,
                        error: Message::assistant_text("Request was aborted"),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            } else if response.stop_reason == StopReason::Error {
                let _ = producer
                    .push(AssistantMessageEvent::Error {
                        reason: StopReason::Error,
                        error: Message::assistant_text(
                            response.error_message.clone().unwrap_or_default(),
                        ),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            } else {
                let _ = producer
                    .push(AssistantMessageEvent::Done {
                        reason: response.stop_reason,
                        message: Message::assistant(response.content.clone()),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            }

            // Log inbound response
            if let Some(ref logger) = raw_logger {
                let record = cog_core::RawRecord {
                    meta: cog_core::RawMeta {
                        version: "1.0".into(),
                        stream: "llm_raw".into(),
                        recorded_at: chrono::Utc::now(),
                        recorded_by: "sf-llm".into(),
                        sequence: 0,
                        trace_id: uuid::Uuid::new_v4().to_string(),
                        span_id: None,
                    },
                    context: cog_core::RawContext::default(),
                    payload: cog_core::RawPayload {
                        direction: "inbound".into(),
                        transport: "openai".into(),
                        format: Some("json".into()),
                        raw: match serde_json::to_value(&response) {
                            Ok(v) => v,
                            Err(_) => {
                                serde_json::json!({"stop_reason": format!("{:?}", response.stop_reason)})
                            }
                        },
                    },
                };
                if let Err(e) = logger.write(record).await {
                    tracing::warn!("RawLogger write failed (llm_raw inbound): {}", e);
                }
            }

            producer.end(response);
        });

        Ok(stream)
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
        let mut stream = self.chat_stream(messages, options).await?;
        // The stream result future can race with the producer task and return a
        // default ChatResponse when the producer is dropped before calling end().
        // To make chat() reliable we therefore reconstruct the final response
        // from the Done event, which always carries the full assistant message.
        //
        // No clock here: the stream ends by its own rules — the provider closes
        // it, it errors, or it goes quiet past the event gap declared in
        // `provider::STREAM_EVENT_TIMEOUT`, which ends the producer and drops
        // this channel. A clock at this level would be a second, coarser wall
        // over the same work, and the one that fired first threw away a
        // response the stream layer was still producing.
        let mut final_message: Option<Message> = None;
        while let Some(event) = stream.next().await {
            if let AssistantMessageEvent::Done { message, .. } = event {
                final_message = Some(message);
            }
        }

        let mut response = stream.result().await;
        if let Some(Message::Assistant { content, .. }) = final_message {
            response.content = content;
        }
        Ok(response)
    }

    // prompt: not-an-instruction — 探活请求，模型看不到它
    async fn health_check(&self) -> bool {
        match self
            .chat(
                &[Message::user("hi")],
                &ChatOptions {
                    max_tokens: Some(1),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!("OpenAI health check failed: {}", e);
                false
            }
        }
    }
}

pub(crate) async fn finish_block(
    block: &ContentBlock,
    idx: usize,
    producer: &AssistantMessageEventProducer,
) {
    match block {
        ContentBlock::Text { text, .. } => {
            let _ = producer
                .push(AssistantMessageEvent::TextEnd {
                    content_index: idx,
                    content: text.clone(),
                    timestamp: chrono::Utc::now(),
                })
                .await;
        }
        ContentBlock::Thinking { thinking, .. } => {
            let _ = producer
                .push(AssistantMessageEvent::ThinkingEnd {
                    content_index: idx,
                    content: thinking.clone(),
                    timestamp: chrono::Utc::now(),
                })
                .await;
        }
        ContentBlock::ToolCall {
            id,
            name,
            arguments,
            ..
        } => {
            let _ = producer
                .push(AssistantMessageEvent::ToolCallEnd {
                    content_index: idx,
                    tool_call: cog_core::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        arguments: arguments.clone(),
                    },
                    timestamp: chrono::Utc::now(),
                })
                .await;
        }
        _ => {}
    }
}

fn map_stop_reason(reason: &str) -> (StopReason, Option<String>) {
    match reason {
        "stop" | "end" => (StopReason::Stop, None),
        "length" => (StopReason::Length, None),
        "function_call" | "tool_calls" => (StopReason::ToolUse, None),
        "content_filter" => (
            StopReason::Error,
            Some("Provider finish_reason: content_filter".to_string()),
        ),
        "network_error" => (
            StopReason::Error,
            Some("Provider finish_reason: network_error".to_string()),
        ),
        _ => (
            StopReason::Error,
            Some(format!("Provider finish_reason: {}", reason)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiType, ModelCost, Provider};
    use std::collections::HashMap;

    fn test_model() -> Model {
        Model {
            id: "k3".into(),
            name: "k3".into(),
            api: ApiType::OpenAICompletions,
            provider: Provider::OpenAI,
            base_url: "http://gateway-internal:8081/v1".into(),
            context_window: 128_000,
            max_tokens: 8192,
            supports_tools: true,
            supports_streaming: true,
            supports_vision: false,
            supports_reasoning: true,
            cost: ModelCost {
                input: 0.0,
                output: 0.0,
                cache_read: 0.0,
                cache_write: 0.0,
            },
            headers: HashMap::new(),
        }
    }

    #[test]
    fn assistant_tool_calls_are_serialized() {
        let provider = OpenAIProvider::new(test_model(), "key");
        let assistant = Message::assistant(vec![
            ContentBlock::text("我先请求一下"),
            ContentBlock::tool_call(
                "call_123",
                "http_request",
                json!({"url": "https://example.com"}),
            ),
        ]);
        let tool_result = Message::tool_result_text("call_123", "http_request", "{\"status\":200}");
        let messages = vec![Message::system("sys"), assistant, tool_result];

        let body = provider.build_request_body(&messages, &ChatOptions::default());
        let msgs = body["messages"].as_array().unwrap();
        let wire_calls = msgs[1]["tool_calls"].as_array().unwrap();
        assert_eq!(wire_calls.len(), 1);
        assert_eq!(wire_calls[0]["id"], "call_123");
        assert_eq!(wire_calls[0]["type"], "function");
        assert_eq!(wire_calls[0]["function"]["name"], "http_request");
        assert_eq!(
            wire_calls[0]["function"]["arguments"],
            serde_json::Value::String("{\"url\":\"https://example.com\"}".into())
        );
        assert_eq!(msgs[2]["role"], "tool");
        assert_eq!(msgs[2]["tool_call_id"], "call_123");
    }

    #[test]
    fn assistant_thinking_is_passed_back_as_reasoning_content() {
        let provider = OpenAIProvider::new(test_model(), "key");
        let assistant = Message::assistant(vec![
            ContentBlock::thinking("先想一下："),
            ContentBlock::thinking("调用 http_request"),
            ContentBlock::text("我来请求一下"),
            ContentBlock::tool_call(
                "call_123",
                "http_request",
                json!({"url": "https://example.com"}),
            ),
        ]);
        let tool_result = Message::tool_result_text("call_123", "http_request", "{\"status\":200}");
        let messages = vec![Message::system("sys"), assistant, tool_result];

        let body = provider.build_request_body(&messages, &ChatOptions::default());
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs[1]["reasoning_content"], "先想一下：调用 http_request");
        assert_eq!(msgs[1]["content"], "我来请求一下");
        let wire_calls = msgs[1]["tool_calls"].as_array().unwrap();
        assert_eq!(wire_calls.len(), 1);
        assert_eq!(wire_calls[0]["id"], "call_123");
        assert_eq!(wire_calls[0]["function"]["name"], "http_request");
        assert_eq!(
            wire_calls[0]["function"]["arguments"],
            serde_json::Value::String("{\"url\":\"https://example.com\"}".into())
        );
    }

    #[test]
    fn assistant_without_tool_calls_has_no_tool_calls_field() {
        let provider = OpenAIProvider::new(test_model(), "key");
        let messages = vec![Message::system("sys"), Message::assistant_text("plain")];
        let body = provider.build_request_body(&messages, &ChatOptions::default());
        let msgs = body["messages"].as_array().unwrap();
        assert!(msgs[1].get("tool_calls").is_none());
    }

    #[test]
    fn text_tool_calls_parsed_from_bare_payload() {
        let text = r#"{"action":"tool_calls","calls":[{"name":"run_command","arguments":{"command":"cargo fmt"}}]}"#;
        let (residual, calls) = extract_text_tool_calls(text).unwrap();
        assert!(residual.is_empty());
        assert_eq!(calls.len(), 1);
        match &calls[0] {
            ContentBlock::ToolCall {
                name, arguments, ..
            } => {
                assert_eq!(name, "run_command");
                assert_eq!(arguments["command"], "cargo fmt");
            }
            other => panic!("expected tool call, got {other:?}"),
        }
    }

    #[test]
    fn text_tool_calls_parsed_from_prose_wrapped_payload() {
        let text = "我先检查一下代码。\n{\"action\":\"tool_calls\",\"calls\":[{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"src/main.rs\\\"}\"},{\"name\":\"run_command\",\"arguments\":{\"command\":\"ls\"}}]}\n先读文件再列目录。";
        let (residual, calls) = extract_text_tool_calls(text).unwrap();
        assert_eq!(calls.len(), 2);
        assert!(residual.contains("我先检查一下代码。"));
        assert!(residual.contains("先读文件再列目录。"));
        match &calls[0] {
            ContentBlock::ToolCall {
                name, arguments, ..
            } => {
                assert_eq!(name, "read_file");
                // arguments arrived as a JSON-encoded string and was normalized.
                assert_eq!(arguments["path"], "src/main.rs");
            }
            other => panic!("expected tool call, got {other:?}"),
        }
    }

    #[test]
    fn text_tool_calls_ignores_plain_text_and_other_actions() {
        assert!(extract_text_tool_calls("just a normal reply").is_none());
        assert!(
            extract_text_tool_calls("{\"action\":\"final_answer\",\"answer\":\"ok\"}").is_none()
        );
        assert!(extract_text_tool_calls("{\"action\":\"tool_calls\",\"calls\":[]}").is_none());
        // Braces inside strings must not break span balancing.
        assert!(extract_text_tool_calls("template literal: {\"x\": \"}\"} done").is_none());
    }

    #[test]
    fn streamed_tool_arguments_normalize_invalid_shapes_to_objects() {
        assert_eq!(
            parse_tool_arguments("{\"command\":\"ls\"}"),
            json!({"command": "ls"})
        );
        // JSON-encoded string wrapping the object.
        assert_eq!(
            parse_tool_arguments("\"{\\\"command\\\":\\\"ls\\\"}\""),
            json!({"command": "ls"})
        );
        // Two concatenated objects: salvage the first one.
        assert_eq!(
            parse_tool_arguments("{\"command\":\"ls\"}{\"command\":\"pwd\"}"),
            json!({"command": "ls"})
        );
        // Double-encoded concatenated shape seen from ark parallel tool calls.
        assert_eq!(
            parse_tool_arguments(
                "\"{\\\"command\\\": \\\"ls; pwd\\\"}{\\\"command\\\": \\\"find /\\\"}\""
            ),
            json!({"command": "ls; pwd"})
        );
        assert_eq!(parse_tool_arguments(""), json!({}));
        assert_eq!(parse_tool_arguments("not json"), json!({}));

        // Wire serialization must always emit an object, never a bare string.
        // The tool result keeps the chain valid so the edge guard retains c1.
        let bad = Message::assistant(vec![ContentBlock::tool_call(
            "c1",
            "run_command",
            serde_json::Value::String("{\"a\":1}{\"b\":2}".into()),
        )]);
        let ok = Message::tool_result_text("c1", "run_command", "done");
        let provider = OpenAIProvider::new(test_model(), "key");
        let body = provider.build_request_body(&[bad, ok], &ChatOptions::default());
        let args = &body["messages"][0]["tool_calls"][0]["function"]["arguments"];
        let parsed: serde_json::Value = serde_json::from_str(args.as_str().unwrap()).unwrap();
        assert_eq!(parsed, json!({"a": 1}));
    }

    #[derive(Debug)]
    struct SseClient {
        body: Vec<u8>,
    }

    #[async_trait::async_trait]
    impl cog_core::HttpClient for SseClient {
        async fn execute(&self, _req: cog_core::HttpRequest) -> SFResult<cog_core::HttpResponse> {
            unreachable!("stream path only")
        }
        async fn execute_stream(
            &self,
            _req: cog_core::HttpRequest,
        ) -> SFResult<cog_core::HttpStreamResponse> {
            let chunk: Result<bytes::Bytes, SFError> = Ok(bytes::Bytes::from(self.body.clone()));
            let stream: cog_core::HttpBodyStream = Box::pin(futures::stream::iter(vec![chunk]));
            Ok(cog_core::HttpStreamResponse {
                status: 200,
                headers: std::collections::HashMap::new(),
                stream,
            })
        }
    }

    /// 非 2xx 的桩：上游拒绝时状态码与响应头一起到。
    #[derive(Debug)]
    struct RefusingSseClient {
        status: u16,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    #[async_trait::async_trait]
    impl cog_core::HttpClient for RefusingSseClient {
        async fn execute(&self, _req: cog_core::HttpRequest) -> SFResult<cog_core::HttpResponse> {
            unreachable!("stream path only")
        }
        async fn execute_stream(
            &self,
            _req: cog_core::HttpRequest,
        ) -> SFResult<cog_core::HttpStreamResponse> {
            let chunk: Result<bytes::Bytes, SFError> = Ok(bytes::Bytes::from(self.body.clone()));
            let stream: cog_core::HttpBodyStream = Box::pin(futures::stream::iter(vec![chunk]));
            Ok(cog_core::HttpStreamResponse {
                status: self.status,
                headers: self.headers.clone(),
                stream,
            })
        }
    }

    /// 上游拒绝时明说的等待要落到响应上：读这个头的就是具体客户端，丢了它，
    /// 调度器只能拿状态码去猜一个上游从没说过的时刻。两种大小写都要认——
    /// HTTP 头名不区分大小写，各家客户端保留的原始大小写不同。
    #[tokio::test]
    async fn a_refused_stream_carries_the_stated_wait() {
        for name in ["Retry-After", "retry-after"] {
            let provider = OpenAIProvider::new(test_model(), "key").with_client(
                std::sync::Arc::new(RefusingSseClient {
                    status: 429,
                    headers: HashMap::from([(name.to_string(), "90".to_string())]),
                    body: br#"{"error":{"type":"rate_limit_exceeded"}}"#.to_vec(),
                }),
            );

            let mut stream = provider
                .chat_stream(&[Message::user("hi")], &ChatOptions::default())
                .await
                .expect("stream starts");
            while stream.next().await.is_some() {}
            let response = stream.result().await;

            assert_eq!(
                response.upstream_failure,
                Some(UpstreamFailure::RateLimited),
                "{name}"
            );
            assert_eq!(response.retry_after_secs, Some(90), "{name}");
        }
    }

    #[tokio::test]
    async fn parallel_stream_tool_calls_keep_distinct_indices() {
        let mut sse = String::new();
        let mut evt = |obj: &str| sse.push_str(&format!("data: {obj}\n\n"));
        evt(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_0","type":"function","function":{"name":"run_command","arguments":""}}]}}]}"#,
        );
        evt(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"com"}}]}}]}"#,
        );
        evt(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"mand\":\"ls\"}"}}]}}]}"#,
        );
        evt(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_1","type":"function","function":{"name":"run_command","arguments":""}}]}}]}"#,
        );
        evt(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"{\"command\":\"pwd\"}"}}]}}]}"#,
        );
        evt(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#);
        evt("[DONE]");

        let provider =
            OpenAIProvider::new(test_model(), "key").with_client(std::sync::Arc::new(SseClient {
                body: sse.into_bytes(),
            }));
        let mut stream = provider
            .chat_stream(&[Message::user("do things")], &ChatOptions::default())
            .await
            .expect("stream starts");
        while stream.next().await.is_some() {}
        let response = stream.result().await;
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        let calls: Vec<_> = response
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ToolCall {
                    id,
                    name,
                    arguments,
                    ..
                } => Some((id.as_str(), name.as_str(), arguments.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            calls.len(),
            2,
            "two parallel calls must not merge: {calls:?}"
        );
        assert_eq!(calls[0].0, "call_0");
        assert_eq!(calls[0].1, "run_command");
        assert_eq!(calls[0].2, json!({"command": "ls"}));
        assert_eq!(calls[1].0, "call_1");
        assert_eq!(calls[1].2, json!({"command": "pwd"}));
    }

    #[test]
    fn chain_validity_strips_unanswered_tool_calls() {
        let messages = vec![
            Message::user("do it"),
            Message::assistant(vec![
                ContentBlock::text("checking"),
                ContentBlock::tool_call("run_command:0", "run_command", json!({"command": "ls"})),
                ContentBlock::tool_call("run_command:1", "run_command", json!({"command": "pwd"})),
            ]),
        ];
        let (out, repair) = cog_core::enforce_tool_chain_validity(&messages);
        assert_eq!(out.len(), 2);
        assert_eq!(repair.stripped_assistants, 1);
        assert!(
            out[1].tool_calls().is_empty(),
            "unanswered tool_calls must be stripped before sending"
        );
        assert!(out[1].content().contains("checking"));
    }

    #[test]
    fn chain_validity_drops_orphan_tool_results() {
        let messages = vec![
            Message::user("do it"),
            Message::tool_result_text("ghost:0", "run_command", "ok"),
            Message::assistant(vec![ContentBlock::tool_call(
                "run_command:0",
                "run_command",
                json!({"command": "ls"}),
            )]),
            Message::tool_result_text("run_command:0", "run_command", "done"),
        ];
        let (out, repair) = cog_core::enforce_tool_chain_validity(&messages);
        assert_eq!(repair.dropped_tool_results, 1);
        assert_eq!(
            out.len(),
            3,
            "orphan result dropped, valid pair kept: {out:?}"
        );
        assert!(matches!(out[2], Message::ToolResult { .. }));
    }

    #[test]
    fn chain_validity_reattaches_interleaved_tool_results() {
        // Two concurrent runs on one journal can append their assistant
        // messages before either run's tool results land. Strict providers
        // require each assistant's results to immediately follow it.
        let messages = vec![
            Message::user("do it"),
            Message::assistant(vec![ContentBlock::tool_call(
                "a:0",
                "run_command",
                json!({"command": "ls"}),
            )]),
            Message::assistant(vec![ContentBlock::tool_call(
                "b:0",
                "run_command",
                json!({"command": "pwd"}),
            )]),
            Message::tool_result_text("b:0", "run_command", "b-done"),
            Message::tool_result_text("a:0", "run_command", "a-done"),
        ];
        let (out, repair) = cog_core::enforce_tool_chain_validity(&messages);
        assert!(!repair.is_clean());
        assert_eq!(repair.stripped_assistants, 0);
        assert_eq!(repair.dropped_tool_results, 0);
        assert_eq!(repair.reordered_tool_results, 1);
        let roles: Vec<&str> = out
            .iter()
            .map(|m| match m {
                Message::User { .. } => "user",
                Message::Assistant { .. } => "assistant",
                Message::ToolResult { .. } => "tool",
                Message::System { .. } => "system",
            })
            .collect();
        assert_eq!(
            roles,
            vec!["user", "assistant", "tool", "assistant", "tool"]
        );
        assert!(
            matches!(&out[2], Message::ToolResult { tool_call_id, .. } if tool_call_id == "a:0"),
            "the first assistant must be followed by its own result"
        );
        assert!(
            matches!(&out[4], Message::ToolResult { tool_call_id, .. } if tool_call_id == "b:0"),
            "the second assistant must be followed by its own result"
        );
    }

    #[test]
    fn chain_validity_keeps_valid_chain_untouched() {
        let messages = vec![
            Message::system("sys"),
            Message::user("do it"),
            Message::assistant(vec![ContentBlock::tool_call(
                "a:0",
                "run_command",
                json!({"command": "ls"}),
            )]),
            Message::tool_result_text("a:0", "run_command", "ok"),
            Message::assistant_text("final answer"),
        ];
        let (out, repair) = cog_core::enforce_tool_chain_validity(&messages);
        assert!(repair.is_clean());
        assert_eq!(out, messages);
    }
}
