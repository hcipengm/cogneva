//! A chat prompt reaches an employee without a task id. Work that changes the
//! workspace still has to start on the task graph first: a write tool in that
//! turn is refused until `start_task` returns a task id. Otherwise the model can
//! spend a whole turn editing a checkout no task row ever heard of.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use cog_agent::Agent;
use cog_core::ToolRegistry as _;
use cog_core::{
    AssistantMessageEvent, ChatOptions, ChatResponse, CompleteOptions, ContentBlock, EventStream,
    FactEvent, InboxMessage, LlmClient, Message, RuntimeConfig, SFResult, StopReason, Tool,
    ToolCall, ToolImplementation, Usage,
};

#[derive(Default)]
struct RecordedEvents {
    rows: std::sync::Mutex<Vec<FactEvent>>,
}

#[async_trait]
impl cog_core::EventStore for RecordedEvents {
    fn writer(&self) -> &str {
        "test"
    }

    fn next_event_id(&self) -> String {
        format!("01TESTEVENT{:019}", self.rows.lock().unwrap().len())
    }

    async fn append(&self, event: FactEvent) -> SFResult<()> {
        self.rows.lock().unwrap().push(event);
        Ok(())
    }
}

struct ScriptedLlm {
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for ScriptedLlm {
    async fn chat_stream(
        &self,
        _messages: &[Message],
        _options: &ChatOptions,
    ) -> SFResult<cog_core::AssistantMessageEventStream> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let tool = match call {
            0 => Some(ToolCall {
                id: "call-edit-before-task".into(),
                name: "edit_file".into(),
                arguments: serde_json::json!({"path": "a.rs", "content": "x"}),
            }),
            1 => Some(ToolCall {
                id: "call-start-task".into(),
                name: "start_task".into(),
                arguments: serde_json::json!({
                    "goal": "fix it",
                    "terminal": "fixed",
                    "now": "not fixed",
                    "gap": "missing fix"
                }),
            }),
            2 => Some(ToolCall {
                id: "call-edit-after-task".into(),
                name: "edit_file".into(),
                arguments: serde_json::json!({"path": "a.rs", "content": "x"}),
            }),
            _ => None,
        };
        let (stream, mut producer) = EventStream::with_capacity(8);
        tokio::spawn(async move {
            let body = if tool.is_some() { "" } else { "done" };
            let _ = producer
                .push(AssistantMessageEvent::Start {
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let _ = producer
                .push(AssistantMessageEvent::TextDelta {
                    content_index: 0,
                    delta: body.to_string(),
                    timestamp: chrono::Utc::now(),
                })
                .await;
            let mut content = vec![ContentBlock::text(body)];
            if let Some(tool) = tool.clone() {
                content.push(ContentBlock::tool_call(
                    &tool.id,
                    &tool.name,
                    tool.arguments.clone(),
                ));
                let _ = producer
                    .push(AssistantMessageEvent::ToolCallEnd {
                        content_index: 1,
                        tool_call: tool,
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
            }
            producer.end(ChatResponse {
                content,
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
            });
        });
        Ok(stream)
    }

    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &CompleteOptions,
    ) -> SFResult<cog_core::AssistantMessageEventStream> {
        unimplemented!("the kernel loop streams")
    }

    async fn chat(&self, _messages: &[Message], _options: &ChatOptions) -> SFResult<ChatResponse> {
        unimplemented!("the kernel loop streams")
    }

    async fn health_check(&self) -> bool {
        true
    }
}

fn named_tool(name: &str, result: serde_json::Value, runs: Arc<AtomicUsize>) -> Tool {
    Tool {
        name: name.into(),
        description: "test tool".into(),
        parameters: serde_json::json!({"type": "object"}),
        implementation: ToolImplementation::Native(Arc::new(move |_args| {
            let result = result.clone();
            let runs = runs.clone();
            Box::pin(async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok(result)
            })
        })),
    }
}

#[tokio::test]
async fn a_chat_turn_must_file_a_task_before_it_writes_the_tree() {
    let edit_runs = Arc::new(AtomicUsize::new(0));
    let task_runs = Arc::new(AtomicUsize::new(0));
    let tools = cog_agent::ToolRegistry::new();
    tools.register(named_tool(
        "edit_file",
        serde_json::json!({"edited": true}),
        edit_runs.clone(),
    ));
    tools.register(named_tool(
        "start_task",
        serde_json::json!({
            "filed": true,
            "task_id": "work-1",
            "event_id": "work-1",
            "queued": true
        }),
        task_runs.clone(),
    ));

    let events = Arc::new(RecordedEvents::default());
    let agent = Agent::new(
        RuntimeConfig {
            agent_id: "employee-chat-gate".into(),
            role: "employee".into(),
            max_iterations: 8,
            ..Default::default()
        },
        Arc::new(ScriptedLlm {
            calls: AtomicUsize::new(0),
        }),
    )
    .with_tools(tools)
    .with_intent_events(events.clone());
    agent.start().await;
    agent
        .handle_inbox(InboxMessage::Prompt {
            goal: serde_json::json!("修一下这个文件"),
            reply_stream: None,
            from_agent: None,
            intent: Some("01ARRIVALCHAT".into()),
        })
        .await
        .expect("the prompt turn runs");

    assert_eq!(
        task_runs.load(Ordering::SeqCst),
        1,
        "the turn filed its task"
    );
    assert_eq!(
        edit_runs.load(Ordering::SeqCst),
        1,
        "only the edit after start_task may touch the tree; the pre-task edit has to be refused"
    );
    let rows = events.rows.lock().unwrap();
    let triaged: Vec<_> = rows
        .iter()
        .filter_map(|event| match &event.payload {
            cog_core::EventPayload::IntentTriaged(fact) => Some(fact),
            _ => None,
        })
        .collect();
    assert_eq!(
        triaged.len(),
        1,
        "the prompt arrival gets exactly one triage fact"
    );
    assert_eq!(triaged[0].decision, "task");
    assert_eq!(triaged[0].task_id, "work-1");
    assert_eq!(triaged[0].causation.as_deref(), Some("01ARRIVALCHAT"));
}
