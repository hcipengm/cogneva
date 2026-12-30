//! 续跑的唯一依据是 `llm_call` 正本：最近一次调用的请求消息 + 响应里是否带
//! 工具调用。这里用假的 LlmClient 返回一条 `latest_call`，判三件事：
//! - 开着且只有只读工具未完成 ⇒ 工具重跑，且首问请求里带它的结果；
//! - 开着且是有外部效果的工具 ⇒ 不重跑，把中断事实交给模型；
//! - 最近一次响应没有工具调用 ⇒ 那次已交付完，下一次从零开始不重放旧话。

use async_trait::async_trait;
use cog_agent::AgentRuntime;
use cog_core::ToolRegistry as _;
use cog_core::{
    AgentEvent, AssistantMessageEvent, ContentBlock, LlmCall, LlmClient, Message, RuntimeConfig,
    SFResult,
};
use cog_llm::{
    AssistantMessageEventStream, ChatOptions, ChatResponse, CompleteOptions, StopReason, Usage,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn call_record(request_messages: Vec<Message>, response_content: Vec<ContentBlock>) -> LlmCall {
    let request = serde_json::json!({ "messages": request_messages }).to_string();
    let response = serde_json::json!({ "content": response_content }).to_string();
    LlmCall {
        call_id: "row:resume".into(),
        upstream: "-".into(),
        api_style: "-".into(),
        model: "m".into(),
        result: "ok".into(),
        input_tokens: 1,
        output_tokens: 1,
        cached_tokens: 0,
        cache_created_tokens: None,
        origin: "gateway_pool".into(),
        owner: None,
        latency_ms: Some(1),
        task_id: Some("task".into()),
        actor: "agent:worker".into(),
        cost_micros: None,
        price_book: None,
        batch_id: None,
        session: None,
        pace: None,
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
        request_bytes: Some(request.len() as u64),
        response_sha256: None,
        response_bytes: Some(response.len() as u64),
        response_seen_bytes: Some(response.len() as u64),
        request_body_oid: None,
        response_body_oid: None,
        stage: None,
        request_body: Some(request),
        response_body: Some(response),
        at: chrono::Utc::now(),
    }
}

struct FakeLlm {
    latest: Option<LlmCall>,
    seen: Mutex<Vec<Vec<Message>>>,
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for FakeLlm {
    async fn chat(&self, _messages: &[Message], _options: &ChatOptions) -> SFResult<ChatResponse> {
        unreachable!("streaming path")
    }

    async fn chat_stream(
        &self,
        messages: &[Message],
        _options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.seen.lock().unwrap().push(messages.to_vec());
        let (stream, mut producer) =
            AssistantMessageEventStream::with_capacity(cog_llm::DEFAULT_STREAM_CAPACITY);
        tokio::spawn(async move {
            let text = "{\"result\":\"done\"}".to_string();
            let content = vec![ContentBlock::text(text.clone())];
            let response = ChatResponse {
                content: content.clone(),
                api: "mock".into(),
                provider: "mock".into(),
                model: "mock".into(),
                response_id: None,
                usage: Usage::default(),
                stop_reason: StopReason::Stop,
                error_message: None,
                upstream_failure: None,
                retry_after_secs: None,
                timestamp: chrono::Utc::now(),
            };
            let _ = producer
                .push(AssistantMessageEvent::Start {
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(AssistantMessageEvent::TextStart {
                    content_index: 0,
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: text.clone(),
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(AssistantMessageEvent::TextEnd {
                    content_index: 0,
                    content: text,
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(AssistantMessageEvent::Done {
                    reason: StopReason::Stop,
                    message: Message::assistant(content),
                    timestamp: chrono::Utc::now(),
                })
                .await;
            producer.end(response);
        });
        Ok(stream)
    }

    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &CompleteOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        unreachable!("not used")
    }

    async fn health_check(&self) -> bool {
        true
    }

    async fn latest_call(&self, _actor: &str, _task_id: Option<&str>) -> SFResult<Option<LlmCall>> {
        Ok(self.latest.clone())
    }
}

fn counting_tool(name: &str, runs: Arc<AtomicUsize>) -> cog_core::Tool {
    cog_core::Tool {
        name: name.to_string(),
        description: "counts how often it ran".into(),
        parameters: serde_json::json!({"type": "object"}),
        implementation: cog_core::ToolImplementation::Native(Arc::new(move |_args| {
            let runs = runs.clone();
            Box::pin(async move {
                runs.fetch_add(1, Ordering::Relaxed);
                Ok(serde_json::json!({"ok": true}))
            })
        })),
    }
}

fn runtime(
    agent_id: &str,
    task_id: &str,
    runs: &[(&str, Arc<AtomicUsize>)],
) -> (AgentRuntime, mpsc::Receiver<AgentEvent>) {
    let registry = cog_agent::ToolRegistry::new();
    for (name, counter) in runs {
        registry.register(counting_tool(name, counter.clone()));
    }
    let (tx, rx) = mpsc::channel::<AgentEvent>(256);
    let agent = AgentRuntime::new(
        RuntimeConfig {
            stated_directions: Vec::new(),
            agent_id: agent_id.into(),
            role: "worker".to_string(),
            max_iterations: 4,
            context_window_size: Some(60_000),
            skill_cache_ttl_secs: 30,
            think_stall_timeout_secs: 240,
            skill_config: None,
            crew_id: None,
            squad_id: None,
            owner_task_id: Some(task_id.to_string()),
        },
        tx,
    )
    .with_tools(registry);
    (agent, rx)
}

#[tokio::test]
async fn an_interrupted_read_is_rerun_from_the_canonical_call() {
    let _guard = cog_core::progress::async_test_lock().await;
    let runs = Arc::new(AtomicUsize::new(0));
    let tool_call = ContentBlock::ToolCall {
        id: "call-1".into(),
        name: "read_file".into(),
        arguments: serde_json::json!({"path": "a.rs"}),
        thought_signature: None,
    };
    let llm = FakeLlm {
        latest: Some(call_record(
            vec![Message::user("{\"task\":\"read a.rs\"}")],
            vec![tool_call],
        )),
        seen: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    };
    let (mut rt, _events) = runtime("worker", "task", &[("read_file", runs.clone())]);
    rt.run(serde_json::json!({"task": "read a.rs"}), &llm)
        .await
        .expect("the resumed run finished");
    assert_eq!(runs.load(Ordering::Relaxed), 1, "the read is run again");
    let seen = llm.seen.lock().unwrap().clone();
    let first = seen.first().expect("the model was asked").clone();
    assert!(
        first.iter().any(|m| matches!(
            m,
            Message::ToolResult { tool_call_id, .. } if tool_call_id == "call-1"
        )),
        "the interrupted call has a result before the model is asked again: {first:?}"
    );
    assert_eq!(
        llm.calls.load(Ordering::Relaxed),
        1,
        "the earlier turn is not bought again"
    );
}

#[tokio::test]
async fn an_interrupted_side_effect_is_never_replayed() {
    let _guard = cog_core::progress::async_test_lock().await;
    let runs = Arc::new(AtomicUsize::new(0));
    let tool_call = ContentBlock::ToolCall {
        id: "call-1".into(),
        name: "run_command".into(),
        arguments: serde_json::json!({"command": "git commit -m x"}),
        thought_signature: None,
    };
    let llm = FakeLlm {
        latest: Some(call_record(
            vec![Message::user("{\"task\":\"commit\"}")],
            vec![tool_call],
        )),
        seen: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    };
    let (mut rt, _events) = runtime("worker", "task", &[("run_command", runs.clone())]);
    rt.run(serde_json::json!({"task": "commit"}), &llm)
        .await
        .expect("the resumed run finished");
    assert_eq!(
        runs.load(Ordering::Relaxed),
        0,
        "a side effect is not repeated"
    );
    let seen = llm.seen.lock().unwrap().clone();
    let text = serde_json::to_string(&seen[0]).unwrap();
    assert!(
        text.contains("interrupted"),
        "the model is told it was not repeated: {text}"
    );
}

#[tokio::test]
async fn a_delivered_attempt_is_not_replayed_into_the_next_run() {
    let _guard = cog_core::progress::async_test_lock().await;
    let llm = FakeLlm {
        latest: Some(call_record(
            vec![Message::user("{\"task\":\"old ask\"}")],
            vec![ContentBlock::text("{\"result\":\"done\"}")],
        )),
        seen: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    };
    let (mut rt, _events) = runtime("worker", "task", &[]);
    rt.run(serde_json::json!({"task": "new ask"}), &llm)
        .await
        .expect("the run finished");
    let seen = llm.seen.lock().unwrap().clone();
    let first = serde_json::to_string(&seen[0]).unwrap();
    assert!(
        !first.contains("old ask"),
        "a delivered attempt must not replay: {first}"
    );
}

/// 进程死在流里（响应还没落盘）时，唯一正本里仍有那次调用的请求消息。续跑
/// 必须把它们接回来，而不是把任务当第一次跑：请求里已经有过的话不在新输入里。
#[tokio::test]
async fn a_missing_response_resumes_from_the_recorded_request() {
    let _guard = cog_core::progress::async_test_lock().await;
    let mut rec = call_record(vec![Message::user("{\"task\":\"old ask\"}")], Vec::new());
    rec.response_body = None;
    rec.response_body_oid = None;
    let llm = FakeLlm {
        latest: Some(rec),
        seen: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
    };
    let (mut rt, _events) = runtime("worker", "task", &[]);
    rt.run(serde_json::json!({"task": "new ask"}), &llm)
        .await
        .expect("the resumed run finished");
    let seen = llm.seen.lock().unwrap().clone();
    assert!(!seen.is_empty(), "the model was asked");
    let text = serde_json::to_string(&seen[0]).unwrap();
    assert!(
        text.contains("old ask"),
        "the recorded request is restored before the new turn: {text}"
    );
}
