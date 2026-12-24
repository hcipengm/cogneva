//! principle: feedback_a_reader_must_be_attached_before_the_message_it_waits_for_is_sent
//! principle: feedback_a_timeout_is_a_third_outcome_not_a_send_failure
//! principle: feedback_cleanup_on_the_way_out_never_runs_when_the_future_is_dropped
//! principle: feedback_a_process_global_counter_asserted_from_two_parallel_tests_moves_under_them
//!
//! What the agent-addressing built-ins put on the wire, and what they refuse to
//! put there.
//!
//! The tools exist because agents had no way to address each other: the only
//! other route to an inbox is the gateway's HTTP face, which the processes that
//! run agent loops cannot reach — they hold no credentials on purpose. So the
//! queue is in-process and this is the one producer an agent can call. The
//! listing tool is the other half of the same problem: an agent id is derived
//! from the task and the role, and a squad member knows neither for its peers,
//! so a send tool with no directory has no address to send to.
//!
//! Two properties are decided here rather than in the cluster:
//!
//! - **The payload is the inbox's own wire form.** Producer and consumer are in
//!   crates that do not know about each other, so a message that serializes
//!   into anything other than what [`InboxMessage`] reads is a command that is
//!   delivered to nobody while the publisher reports success.
//! - **The roster is asked first.** An agent id no process holds still gets a
//!   stream key when published to, and a consumer group is created by the
//!   consumer that will never run; the entry then sits in a key nothing reads
//!   and no sweep may take (it is not empty). A miss is an error here, and
//!   nothing is published.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use cog_agent::tools::builtins::{list_agents, send_to_agent};
use cog_core::{
    AgentRegistration, AgentRegistry, EmployeeRecord, InboxMessage, MessageBackend, MessageStream,
    Observable, PendingStats, ResourceInfo, SFResult, ToolImplementation,
};

/// A queue that keeps what it was given.
#[derive(Default)]
struct Recording {
    published: Mutex<Vec<(String, Vec<u8>)>>,
}

impl Recording {
    fn published(&self) -> Vec<(String, Vec<u8>)> {
        self.published.lock().expect("lock").clone()
    }
}

#[async_trait]
impl MessageBackend for Recording {
    async fn publish(&self, subject: &str, payload: &[u8]) -> SFResult<()> {
        self.published
            .lock()
            .expect("lock")
            .push((subject.to_string(), payload.to_vec()));
        Ok(())
    }

    async fn payload_limit(&self, _subject: &str) -> SFResult<Option<usize>> {
        Ok(None)
    }

    async fn subscribe(&self, _subject: &str, _group: &str) -> SFResult<MessageStream> {
        Ok(Box::pin(futures::stream::empty()))
    }

    async fn subscribe_from(
        &self,
        subject: &str,
        group: &str,
        _start_id: &str,
    ) -> SFResult<MessageStream> {
        self.subscribe(subject, group).await
    }

    async fn stop_stream(&self, _subject: &str, _group: &str) {}

    async fn create_consumer_group(&self, _stream: &str, _group: &str) -> SFResult<()> {
        Ok(())
    }

    async fn ack(&self, _stream: &str, _group: &str, _ids: &[String]) -> SFResult<()> {
        Ok(())
    }

    async fn claim_pending(
        &self,
        _stream: &str,
        _group: &str,
        _min_idle_ms: u64,
        _count: usize,
    ) -> SFResult<Option<Vec<(String, Vec<u8>)>>> {
        Ok(None)
    }

    async fn pending_stats(
        &self,
        _stream: &str,
        _group: &str,
        _idle_threshold_ms: u64,
    ) -> SFResult<Option<PendingStats>> {
        Ok(None)
    }

    async fn stream_lag(&self, _stream: &str, _group: &str) -> SFResult<Option<u64>> {
        Ok(None)
    }
}

/// One live entry in the hand-written roster.
type Entry = (&'static str, &'static str);

/// A roster holding the names it was built with.
///
/// Written by hand because what is being checked is that the tools ask the
/// roster at all, and a registry that records nothing could not show that.
struct Roster {
    live: Vec<Entry>,
}

impl Roster {
    /// Entries that only need to exist: role `probe`.
    fn new(live: &[&'static str]) -> Self {
        Self {
            live: live.iter().map(|id| (*id, "probe")).collect(),
        }
    }

    fn with_roles(rows: &[Entry]) -> Self {
        Self {
            live: rows.to_vec(),
        }
    }
}

#[async_trait]
impl AgentRegistry for Roster {
    async fn register(&self, _registration: &AgentRegistration) -> SFResult<()> {
        Ok(())
    }

    async fn heartbeat(&self, _agent_id: &str) -> SFResult<()> {
        Ok(())
    }

    async fn deregister(&self, _agent_id: &str) -> SFResult<()> {
        Ok(())
    }

    async fn get(&self, agent_id: &str) -> SFResult<Option<AgentRegistration>> {
        Ok(self
            .live
            .iter()
            .find(|(id, _)| *id == agent_id)
            .map(|(id, role)| registration(id, role)))
    }

    async fn list(&self) -> SFResult<Vec<AgentRegistration>> {
        Ok(self
            .live
            .iter()
            .map(|(id, role)| registration(id, role))
            .collect())
    }

    async fn list_by_role(&self, role: &str) -> SFResult<Vec<AgentRegistration>> {
        Ok(self
            .live
            .iter()
            .filter(|(_, r)| *r == role)
            .map(|(id, role)| registration(id, role))
            .collect())
    }

    /// 名册行：目录里的名字从这里来，不是从 id 算出来的。
    async fn employees(&self) -> SFResult<Vec<EmployeeRecord>> {
        let now = chrono::Utc::now();
        Ok(self
            .live
            .iter()
            .enumerate()
            .map(|(slot, (id, _role))| EmployeeRecord {
                agent_id: (*id).to_string(),
                number: Some(slot as u32 + 1),
                first_seen: now,
                last_seen: now,
                retired_at: None,
            })
            .collect())
    }
}

fn registration(agent_id: &str, role: &str) -> AgentRegistration {
    let now = chrono::Utc::now();
    AgentRegistration {
        agent_id: agent_id.to_string(),
        role: role.into(),
        workspace_id: "probe".into(),
        resources: ResourceInfo::default(),
        hostname: "probe".into(),
        pod_ip: "127.0.0.1".into(),
        registered_at: now,
        last_heartbeat: now,
    }
}

/// Call the tool the way the registry does.
async fn call<B: MessageBackend + 'static>(
    backend: Arc<B>,
    roster: Arc<Roster>,
    args: serde_json::Value,
) -> SFResult<serde_json::Value> {
    let tool = send_to_agent(backend, roster, None, None, None, None, usize::MAX);
    match tool.implementation {
        ToolImplementation::Native(handler) => (handler)(args).await,
        _ => panic!("send_to_agent is a native tool"),
    }
}

/// Call the listing tool the way the registry does.
async fn call_list(roster: Arc<Roster>, args: serde_json::Value) -> SFResult<serde_json::Value> {
    let tool = list_agents(roster);
    match tool.implementation {
        ToolImplementation::Native(handler) => (handler)(args).await,
        _ => panic!("list_agents is a native tool"),
    }
}

/// What the directory returns is exactly what the send path will accept.
///
/// The two tools read the same roster, and this is the property that makes the
/// pair usable: an id copied out of one result and handed to the other is
/// delivered, not refused. A directory built from a different source would look
/// right and address nobody.
#[tokio::test]
async fn an_id_the_directory_lists_is_an_id_the_send_tool_delivers_to() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-reviewer", "reviewer"),
        ("squad:task-1-coder", "coder"),
    ]));
    let listed = call_list(roster.clone(), serde_json::json!({}))
        .await
        .expect("listed");

    assert_eq!(listed["count"], serde_json::json!(2));
    let ids: Vec<&str> = listed["agents"]
        .as_array()
        .expect("agents is a list")
        .iter()
        .map(|a| a["agent_id"].as_str().expect("agent_id"))
        .collect();
    assert_eq!(ids, vec!["squad:task-1-reviewer", "squad:task-1-coder"]);

    let backend = Arc::new(Recording::default());
    call(
        backend.clone(),
        roster,
        serde_json::json!({ "agent_id": ids[1], "message": "run the tests" }),
    )
    .await
    .expect("an id from the directory is deliverable");

    assert_eq!(
        backend.published()[0].0,
        cog_core::agent_inbox_stream("squad:task-1-coder"),
        "the delivered stream is the one named by the listed id"
    );
}

/// Every row the directory shows carries the name the workbench shows.
///
/// 名字来自名册行（工号＋姓名），与员工页同一份：一个 agent 读目录时叫同事
/// 的方式，必须和人读名单时看到的方式一模一样。没有这一列，agent 问「我是谁」
/// 只能答自己的路由键——那是 key，不是名字。
#[tokio::test]
async fn every_row_in_the_directory_carries_the_name_the_board_shows() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-reviewer", "reviewer"),
        ("employee:0e2ba053", "employee"),
    ]));
    let listed = call_list(roster, serde_json::json!({}))
        .await
        .expect("listed");

    for row in listed["agents"].as_array().expect("agents is a list") {
        let name = row["display_name"].as_str().expect("display_name");
        assert!(
            name.starts_with('E'),
            "目录里这一行没有工号，读的人分不出是谁: {row}"
        );
        assert!(
            !name.contains('#'),
            "目录里这一行还是机器码: {name} —— 名字应当来自名册行"
        );
        assert_eq!(
            row["number"].as_str(),
            name.split(' ').next(),
            "工号那一列与名字前半截必须是同一个意思: {row}"
        );
    }
}

/// Narrowing the search is a filter over the same list, not a second source.
///
/// Role is the only filter. "Capability" is gone with the per-person column: every
/// digital employee has the same capabilities, so a capability filter could only
/// ever name a role by another word.
#[tokio::test]
async fn the_directory_can_be_narrowed_by_role() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-reviewer", "reviewer"),
        ("squad:task-1-coder", "coder"),
        ("squad:task-1-tester", "tester"),
    ]));

    let reviewers = call_list(roster.clone(), serde_json::json!({ "role": "reviewer" }))
        .await
        .expect("listed");
    assert_eq!(reviewers["count"], serde_json::json!(1));
    assert_eq!(
        reviewers["agents"][0]["agent_id"],
        serde_json::json!("squad:task-1-reviewer")
    );
}

/// The directory no longer advertises a capability filter.
///
/// The parameter was a role name under another spelling; keeping it on the
/// tool's schema would let a caller believe two employees can differ that way.
/// This goes red the day the parameter comes back, before a caller is misled.
#[tokio::test]
async fn the_directory_advertises_no_capability_filter() {
    let tool = list_agents(Arc::new(Roster::new(&["worker-a"])));
    let properties = tool.parameters["properties"]
        .as_object()
        .expect("the schema has properties");
    assert!(
        !properties.contains_key("capability"),
        "a capability filter is a role filter under another name: {properties:?}"
    );
}

#[tokio::test]
async fn a_prompt_reaches_the_inbox_the_consumer_group_reads() {
    let backend = Arc::new(Recording::default());
    let result = call(
        backend.clone(),
        Arc::new(Roster::new(&["worker-a"])),
        serde_json::json!({ "agent_id": "worker-a", "message": "review the patch" }),
    )
    .await
    .expect("delivered");

    let published = backend.published();
    assert_eq!(published.len(), 1, "one call is one message");
    let (subject, payload) = &published[0];
    assert_eq!(
        subject,
        &cog_core::agent_inbox_stream("worker-a"),
        "the subject is built by the same function the consumer uses, not spelled here"
    );
    let decoded: InboxMessage = serde_json::from_slice(payload).expect("the consumer decodes this");
    match decoded {
        InboxMessage::Prompt {
            goal, reply_stream, ..
        } => {
            assert_eq!(goal, serde_json::json!("review the patch"));
            assert_eq!(
                reply_stream, None,
                "a tool call cannot read a reply stream, so it does not ask for one"
            );
        }
        other => panic!("a default kind is a prompt, got {other:?}"),
    }
    assert_eq!(result["delivered"], serde_json::json!(true));
    assert_eq!(result["agent_id"], serde_json::json!("worker-a"));
    assert_eq!(result["kind"], serde_json::json!("prompt"));
}

/// Both other kinds keep the same stream and change only the variant.
#[tokio::test]
async fn steering_and_continue_keep_the_instruction_verbatim() {
    for (kind, expected) in [
        (
            "steering",
            InboxMessage::Steering {
                instruction: "stop refactoring".into(),
                from_agent: None,
                intent: None,
            },
        ),
        (
            "continue",
            InboxMessage::Continue {
                instruction: "now run the tests".into(),
                from_agent: None,
                intent: None,
            },
        ),
    ] {
        let backend = Arc::new(Recording::default());
        call(
            backend.clone(),
            Arc::new(Roster::new(&["worker-a"])),
            serde_json::json!({
                "agent_id": "worker-a",
                "message": match kind { "steering" => "stop refactoring", _ => "now run the tests" },
                "kind": kind
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("{kind} delivered: {e}"));

        let published = backend.published();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].0, cog_core::agent_inbox_stream("worker-a"));
        // Compared as JSON rather than as the enum: the variant equality is
        // what a consumer on the other side of the wire sees, and the enum
        // itself does not derive `PartialEq`.
        assert_eq!(
            serde_json::to_value(
                serde_json::from_slice::<InboxMessage>(&published[0].1).expect("decode")
            )
            .expect("encode"),
            serde_json::to_value(expected).expect("encode")
        );
    }
}

/// The roster gate: no registration means no publish.
///
/// This is the failure the tool exists to prevent. Publishing to an unowned id
/// succeeds, the entry is a non-empty stream the retirement pass must never
/// touch, and nothing will ever read it — a message that looks delivered and
/// is not.
#[tokio::test]
async fn a_message_to_an_unknown_agent_publishes_nothing() {
    let backend = Arc::new(Recording::default());
    let error = call(
        backend.clone(),
        Arc::new(Roster::new(&["worker-a"])),
        serde_json::json!({ "agent_id": "worker-gone", "message": "hello" }),
    )
    .await
    .expect_err("an unknown target is refused");

    assert!(
        error.to_string().contains("worker-gone"),
        "the error names the id that was not found, so the caller can tell a typo \
         from a dead target: {error}"
    );
    assert!(
        backend.published().is_empty(),
        "nothing may be published before the roster answers"
    );
}

/// A kind outside the closed set is refused before anything is written, rather
/// than falling back to the nearest variant.
#[tokio::test]
async fn an_unknown_kind_is_refused_and_publishes_nothing() {
    let backend = Arc::new(Recording::default());
    let error = call(
        backend.clone(),
        Arc::new(Roster::new(&["worker-a"])),
        serde_json::json!({
            "agent_id": "worker-a",
            "message": "hello",
            "kind": "urgent"
        }),
    )
    .await
    .expect_err("an unknown kind is refused");

    assert!(error.to_string().contains("urgent"), "{error}");
    assert!(backend.published().is_empty());
}

/// An empty message is a command that carries no instruction; it is refused at
/// the door rather than waking the target with nothing to do.
#[tokio::test]
async fn an_empty_message_is_refused() {
    let backend = Arc::new(Recording::default());
    let error = call(
        backend.clone(),
        Arc::new(Roster::new(&["worker-a"])),
        serde_json::json!({ "agent_id": "worker-a", "message": "   " }),
    )
    .await
    .expect_err("an empty message is refused");

    assert!(error.to_string().contains("message required"), "{error}");
    assert!(backend.published().is_empty());
}

/// The run's own identity reaches both tools, and reaches them as the same
/// answer.
///
/// A tool is shared by every agent in the process, so the handler cannot know
/// who is calling unless the run says so; what it says arrives here through the
/// task-local the dispatcher sets around the call. The mark matters for the
/// directory because an agent id is derived from a task and a role, and an
/// agent cannot reconstruct either for itself: "which of these peers is me" has
/// no other answer inside the process.
///
/// The two results are asserted together because they are one fact seen twice.
/// A receipt naming a sender the directory does not mark would mean the two
/// tools read identity from different places.
#[tokio::test]
async fn the_run_identity_reaches_the_receipt_and_the_directory_alike() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-coder", "coder"),
        ("squad:task-1-reviewer", "reviewer"),
    ]));
    let backend = Arc::new(Recording::default());

    let (sent, listed) = cog_agent::tools::CALLER_AGENT_ID
        .scope("squad:task-1-reviewer".to_string(), async {
            let sent = call(
                backend.clone(),
                roster.clone(),
                serde_json::json!({ "agent_id": "squad:task-1-coder", "message": "run the tests" }),
            )
            .await
            .expect("sent");
            let listed = call_list(roster.clone(), serde_json::json!({}))
                .await
                .expect("listed");
            (sent, listed)
        })
        .await;

    assert_eq!(sent["from"], serde_json::json!("squad:task-1-reviewer"));
    assert_eq!(listed["caller"], serde_json::json!("squad:task-1-reviewer"));
    let marked: Vec<&str> = listed["agents"]
        .as_array()
        .expect("agents is a list")
        .iter()
        .filter(|a| a["is_me"] == serde_json::json!(true))
        .map(|a| a["agent_id"].as_str().expect("agent_id"))
        .collect();
    assert_eq!(
        marked,
        vec!["squad:task-1-reviewer"],
        "exactly the caller is marked: {listed}"
    );
}

/// 一个 Squad 的成员发给另一个 Squad 的成员，不经中继。
///
/// 员工之间平等：名册上有收信人就发得出去，两个人在不在同一队不影响这条路由。
/// 如果跨队要经过某个中继，那个中继就得知道两边是谁、并且替发信人把话再说一遍
/// ——它于是成了名册上没有的第三个人，而收件人手里的话就不再带着真正说过它的
/// 那个人的身份。
///
/// 断言拆成两半：落在**收件人自己的收件箱**而不是某个共享的跨队 topic 上；
/// 线上那条消息自己写着发信人，收件人不必回头问第二处「这是谁说的」。
#[tokio::test]
async fn a_member_of_one_squad_reaches_a_member_of_another_without_a_relay() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-reviewer", "reviewer"),
        ("squad:task-2-coder", "coder"),
    ]));
    let backend = Arc::new(Recording::default());

    cog_agent::tools::CALLER_AGENT_ID
        .scope("squad:task-1-reviewer".to_string(), async {
            call(
                backend.clone(),
                roster.clone(),
                serde_json::json!({
                    "agent_id": "squad:task-2-coder",
                    "message": "the patch you sent is green, carry on",
                    "kind": "steering"
                }),
            )
            .await
            .expect("another squad's member is addressed like any other employee")
        })
        .await;

    let published = backend.published();
    assert_eq!(published.len(), 1, "one message, and no relay copy of it");
    assert_eq!(
        published[0].0,
        cog_core::agent_inbox_stream("squad:task-2-coder"),
        "it lands in the recipient's own inbox, not on a shared cross-squad topic"
    );
    let decoded: InboxMessage = serde_json::from_slice(&published[0].1).expect("decode");
    assert_eq!(
        decoded.from_agent(),
        Some("squad:task-1-reviewer"),
        "the receiver reads who said it off the message itself: {decoded:?}"
    );
}

/// A run that announced no identity says so, rather than being given a name.
///
/// Both tools are reachable from callers that were never told who they are —
/// a runtime built without an agent config, a tool invoked straight from a
/// test. The honest answer is `null`: a made-up id in the receipt would read as
/// "this message came from X", which is a claim about a sender that does not
/// exist, and in the directory it would mark a row at random.
#[tokio::test]
async fn a_run_with_no_identity_reports_null_and_marks_nobody() {
    let roster = Arc::new(Roster::with_roles(&[
        ("squad:task-1-coder", "coder"),
        ("squad:task-1-reviewer", "reviewer"),
    ]));
    let backend = Arc::new(Recording::default());

    let sent = call(
        backend.clone(),
        roster.clone(),
        serde_json::json!({ "agent_id": "squad:task-1-coder", "message": "run the tests" }),
    )
    .await
    .expect("sent");
    assert_eq!(sent["from"], serde_json::Value::Null);

    let listed = call_list(roster, serde_json::json!({}))
        .await
        .expect("listed");
    assert_eq!(listed["caller"], serde_json::Value::Null);
    assert!(
        listed["agents"]
            .as_array()
            .expect("agents is a list")
            .iter()
            .all(|a| a["is_me"] == serde_json::json!(false)),
        "no row is marked when the caller is unknown: {listed}"
    );
}

/// The ask counters are process-global and cargo runs this file's tests on
/// parallel threads, so the two tests that assert on them take turns: what one
/// books is exactly what the other says was not booked.
static ASK_COUNTS: Mutex<()> = Mutex::new(());

fn ask_counts() -> std::sync::MutexGuard<'static, ()> {
    ASK_COUNTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A queue with a target on the other end: a prompt written to an inbox is
/// treated as if that agent had run it, and the result goes to the stream the
/// request named.
///
/// The target is simulated, deliberately. What is being decided here is the
/// caller's half of the exchange — that it names a stream, opens its reader
/// before the request goes out, hands back what arrives, and releases the
/// stream afterwards. The target's half (running the prompt and publishing the
/// result) is covered where the inbox handler runs.
struct Answering {
    inner: cog_test_support::MemoryMessageBackend,
    answer: Option<serde_json::Value>,
    /// The queue refuses the request itself, after the caller has already
    /// opened its reply stream.
    refuse_publish: bool,
    asked: Mutex<Option<String>>,
    deleted: Mutex<Vec<String>>,
    /// What a reader on the reply stream sees: only what is published after it
    /// subscribed.
    ///
    /// A broadcast channel rather than the memory backend underneath, on
    /// purpose. That backend replays its buffer to every new subscriber, which
    /// would make the ordering bug this test exists for invisible: a caller
    /// that published first and subscribed second would still find the answer
    /// waiting in the buffer. Redis does not replay, so the fake must not
    /// either.
    replies: tokio::sync::broadcast::Sender<(String, Vec<u8>)>,
}

impl Answering {
    fn new(answer: Option<serde_json::Value>) -> Self {
        Self {
            inner: cog_test_support::MemoryMessageBackend::new(),
            answer,
            refuse_publish: false,
            asked: Mutex::new(None),
            deleted: Mutex::new(Vec::new()),
            replies: tokio::sync::broadcast::channel(16).0,
        }
    }

    fn refusing() -> Self {
        Self {
            refuse_publish: true,
            ..Self::new(None)
        }
    }

    fn reply_stream_asked(&self) -> Option<String> {
        self.asked.lock().expect("lock").clone()
    }

    fn deleted(&self) -> Vec<String> {
        self.deleted.lock().expect("lock").clone()
    }
}

#[async_trait]
impl MessageBackend for Answering {
    async fn publish(&self, subject: &str, payload: &[u8]) -> SFResult<()> {
        if subject.starts_with("orchestrator:agent:") {
            let named = match serde_json::from_slice::<InboxMessage>(payload) {
                Ok(InboxMessage::Prompt {
                    reply_stream: Some(stream),
                    ..
                }) => Some(stream),
                _ => None,
            };
            if let Some(stream) = named.as_ref() {
                *self.asked.lock().expect("lock") = Some(stream.clone());
            }
            // Refused after the request has named its stream: the caller has
            // opened a key by then, which is exactly what has to be cleaned up.
            if self.refuse_publish {
                return Err(cog_core::SFError::Agent("queue refused the write".into()));
            }
            if let (Some(_), Some(answer)) = (named, self.answer.as_ref()) {
                let bytes = serde_json::to_vec(answer).expect("encode answer");
                // A subscriber that is not attached yet receives nothing:
                // that is the property under test.
                cog_core::ignore_lost!(self.replies.send(("1-0".to_string(), bytes)));
            }
        }
        self.inner.publish(subject, payload).await
    }

    async fn payload_limit(&self, subject: &str) -> SFResult<Option<usize>> {
        self.inner.payload_limit(subject).await
    }

    async fn subscribe(&self, subject: &str, group: &str) -> SFResult<MessageStream> {
        if subject.starts_with("orchestrator:reply:") {
            let rx = self.replies.subscribe();
            let live = futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.ok().map(|msg| (Ok(msg), rx))
            });
            return Ok(Box::pin(live));
        }
        self.inner.subscribe(subject, group).await
    }

    async fn subscribe_from(
        &self,
        subject: &str,
        group: &str,
        start_id: &str,
    ) -> SFResult<MessageStream> {
        self.inner.subscribe_from(subject, group, start_id).await
    }

    async fn stop_stream(&self, subject: &str, group: &str) {
        self.inner.stop_stream(subject, group).await
    }

    async fn create_consumer_group(&self, stream: &str, group: &str) -> SFResult<()> {
        self.inner.create_consumer_group(stream, group).await
    }

    async fn ack(&self, stream: &str, group: &str, ids: &[String]) -> SFResult<()> {
        self.inner.ack(stream, group, ids).await
    }

    async fn claim_pending(
        &self,
        _stream: &str,
        _group: &str,
        _min_idle_ms: u64,
        _count: usize,
    ) -> SFResult<Option<Vec<(String, Vec<u8>)>>> {
        Ok(None)
    }

    async fn pending_stats(
        &self,
        _stream: &str,
        _group: &str,
        _idle_threshold_ms: u64,
    ) -> SFResult<Option<PendingStats>> {
        Ok(None)
    }

    async fn stream_lag(&self, _stream: &str, _group: &str) -> SFResult<Option<u64>> {
        Ok(None)
    }

    async fn delete_stream(&self, subject: &str) -> SFResult<()> {
        self.deleted.lock().expect("lock").push(subject.to_string());
        self.inner.delete_stream(subject).await
    }
}

/// An ask comes back with the target's answer.
///
/// Before the tool could wait, the one producer an agent can reach returned as
/// soon as the instruction was queued: an agent could address a peer but never
/// hear from it, so a question could only be asked by a caller that had no way
/// to use the answer. The receipt is where the answer arrives, and the stream
/// it arrived on is gone afterwards — a request-scoped stream that outlived its
/// request would be a key per question for the life of the deployment.
#[tokio::test]
async fn an_ask_returns_the_answer_and_releases_the_stream_it_arrived_on() {
    let backend = Arc::new(Answering::new(Some(
        serde_json::json!({ "ok": true, "text": "all tests pass" }),
    )));
    let roster = Arc::new(Roster::new(&["squad:task-1-tester"]));

    let receipt = call(
        backend.clone(),
        roster,
        serde_json::json!({
            "agent_id": "squad:task-1-tester",
            "message": "run the tests",
            "expect_reply": true,
            "timeout_ms": 5_000,
        }),
    )
    .await
    .expect("an answer is not an error");

    assert_eq!(receipt["delivered"], serde_json::json!(true));
    assert_eq!(receipt["replied"], serde_json::json!(true));
    assert_eq!(
        receipt["reply"]["text"],
        serde_json::json!("all tests pass")
    );

    let stream = backend
        .reply_stream_asked()
        .expect("the request told the target where to answer");
    assert!(
        stream.starts_with("orchestrator:reply:"),
        "the reply stream is named by the ask, not by the target: {stream}"
    );
    assert_eq!(
        backend.deleted(),
        vec![stream],
        "the stream the answer arrived on is removed once the ask is done"
    );
}

/// A peer that never answers is a wait that ended, not a send that failed.
///
/// The instruction was published, so nothing was lost at the sending end: the
/// target may still be running it. Reporting an error would tell the caller its
/// send failed, which is the opposite of what happened, and it would leave the
/// caller no way to tell a slow peer from a broken channel.
#[tokio::test]
async fn a_peer_that_never_answers_ends_the_wait_without_calling_the_send_a_failure() {
    let backend = Arc::new(Answering::new(None));
    let roster = Arc::new(Roster::new(&["squad:task-1-tester"]));

    let receipt = call(
        backend.clone(),
        roster,
        serde_json::json!({
            "agent_id": "squad:task-1-tester",
            "message": "run the tests",
            "expect_reply": true,
            "timeout_ms": 50,
        }),
    )
    .await
    .expect("a silent peer is not an error");

    assert_eq!(
        receipt["delivered"],
        serde_json::json!(true),
        "the instruction reached the inbox"
    );
    assert_eq!(receipt["replied"], serde_json::json!(false));
    assert_eq!(receipt["reason"], serde_json::json!("timeout"));
    assert!(
        receipt["hint"]
            .as_str()
            .expect("a hint")
            .contains("still be running"),
        "the receipt says the target may still be working on it: {receipt}"
    );
    assert_eq!(
        backend.deleted().len(),
        1,
        "a wait that gave up still releases its stream"
    );
}

/// Only a run can answer, so a command that starts none is refused before
/// anything is written.
///
/// `steering` injects into a run already in progress and `continue` appends to
/// a conversation; neither produces a result of its own. Accepting the flag
/// would spend the caller's whole timeout to learn what the command kind
/// already said.
#[tokio::test]
async fn a_command_that_starts_no_run_cannot_be_asked_for_an_answer() {
    let backend = Arc::new(Answering::new(Some(serde_json::json!({"ok": true}))));
    let roster = Arc::new(Roster::new(&["squad:task-1-tester"]));

    let err = call(
        backend.clone(),
        roster,
        serde_json::json!({
            "agent_id": "squad:task-1-tester",
            "message": "focus on the flaky one",
            "kind": "steering",
            "expect_reply": true,
        }),
    )
    .await
    .expect_err("a steering command has no answer");

    assert!(
        err.to_string().contains("kind=prompt"),
        "the error names the kind that can answer: {err}"
    );
}

/// A turn cancelled mid-wait still ends the stream it opened, and says so.
///
/// The wait deletes the reply stream on every path it reaches. A cancelled turn
/// reaches none of them: the future is dropped at the await it was parked on, so
/// the cleanup after the wait never runs and the key stays in the backend with
/// its consumer group and nobody left to read it. The same happens on the `?`
/// returns between creating the group and starting the wait -- a publish that
/// fails leaves the stream behind just as surely.
///
/// A guard armed when the key starts existing is the only thing that runs on
/// both, and it also has to tell the reader what happened: before it existed a
/// cancelled ask moved no counter at all, so an agent whose turns keep being
/// interrupted looked exactly like one that never asked.
#[tokio::test]
// The guard is a serializer, not shared state: the counters these two tests read
// are process-global, so the lock has to outlive every await in the test for the
// delta to mean anything. Holding a std lock across awaits is the point here.
#[allow(clippy::await_holding_lock)]
async fn a_cancelled_ask_ends_its_stream_and_is_counted_apart_from_a_timeout() {
    let _counts = ask_counts();
    let backend = Arc::new(Answering::new(None));
    let roster = Arc::new(Roster::new(&["squad:task-1-tester"]));

    let tool = send_to_agent(backend.clone(), roster, None, None, None, None, usize::MAX);
    let ToolImplementation::Native(handler) = tool.implementation else {
        panic!("send_to_agent is a native tool");
    };
    let asking = tokio::spawn(async move {
        (handler)(serde_json::json!({
            "agent_id": "squad:task-1-tester",
            "message": "run the tests",
            "expect_reply": true,
            // Long enough that the wait cannot end on its own: what this test
            // cancels has to be a wait that was still in progress.
            "timeout_ms": 60_000,
        }))
        .await
    });

    // The call opens its reply stream before it publishes, and then parks on a
    // reply channel that never carries anything. Wait for the first half.
    let mut stream = None;
    for _ in 0..100 {
        tokio::task::yield_now().await;
        stream = backend.reply_stream_asked();
        if stream.is_some() {
            break;
        }
    }
    let stream = stream.expect("the ask opened its reply stream before waiting");

    asking.abort();
    cog_core::ignore_lost!(asking.await);

    // The guard deletes from a task it spawned on the way out, so let the
    // runtime reach it before reading what the backend saw.
    for _ in 0..100 {
        tokio::task::yield_now().await;
        if !backend.deleted().is_empty() {
            break;
        }
    }
    assert_eq!(
        backend.deleted(),
        vec![stream.clone()],
        "a cancelled ask releases the stream it opened: {stream}"
    );

    let metrics = cog_agent::observable::global_observable()
        .collect_metrics("")
        .await
        .expect("collect_metrics");
    let read = |outcome: &str| {
        metrics
            .iter()
            .find(|m| {
                m.name == "agent_inbox_ask_total"
                    && m.labels.get("outcome").map(String::as_str) == Some(outcome)
            })
            .map(|m| m.value)
    };
    assert_eq!(
        read("abandoned"),
        Some(1.0),
        "a cancelled ask is counted under its own outcome, not as a timeout"
    );
}

/// A question the queue never accepted is not an abandoned question.
///
/// The reply stream is opened before the request is published, so a publish
/// that fails leaves the key behind -- the same leak a cancelled turn has, and
/// the same guard has to end it. What it must not do is book the failure as an
/// outcome of asking: the caller is holding an error from the send itself, and
/// `abandoned` has to keep meaning "the asker left while waiting". Counting a
/// refused write there would make the two indistinguishable in the reading that
/// exists to tell them apart.
#[tokio::test]
// Same serializer as the test above: the delta this asserts is meaningless if
// another test books an outcome between the two reads.
#[allow(clippy::await_holding_lock)]
async fn a_question_the_queue_refused_is_not_booked_as_abandoned() {
    let _counts = ask_counts();
    let backend = Arc::new(Answering::refusing());
    let roster = Arc::new(Roster::new(&["squad:task-1-tester"]));

    // The counter is process-global and another test in this file books
    // `abandoned` on purpose, so the claim is about the delta this call moves:
    // nothing.
    let abandoned_before = abandoned_count().await;

    let tool = send_to_agent(backend.clone(), roster, None, None, None, None, usize::MAX);
    let ToolImplementation::Native(handler) = tool.implementation else {
        panic!("send_to_agent is a native tool");
    };
    let refused = (handler)(serde_json::json!({
        "agent_id": "squad:task-1-tester",
        "message": "run the tests",
        "expect_reply": true,
        "timeout_ms": 60_000,
    }))
    .await;
    assert!(
        refused.is_err(),
        "a refused publish is the caller's error to see: {refused:?}"
    );

    for _ in 0..100 {
        tokio::task::yield_now().await;
        if !backend.deleted().is_empty() {
            break;
        }
    }
    let stream = backend
        .reply_stream_asked()
        .expect("the reply stream was opened before the publish was attempted");
    assert_eq!(
        backend.deleted(),
        vec![stream],
        "the stream the failed send had already opened is ended"
    );

    assert_eq!(
        abandoned_count().await,
        abandoned_before,
        "a publish that failed never became a question, so no ask outcome is booked for it"
    );
}

/// The cancelled asks the whole process has booked so far.
async fn abandoned_count() -> f64 {
    let metrics = cog_agent::observable::global_observable()
        .collect_metrics("")
        .await
        .expect("collect_metrics");
    metrics
        .iter()
        .find(|m| {
            m.name == "agent_inbox_ask_total"
                && m.labels.get("outcome").map(String::as_str) == Some("abandoned")
        })
        .map(|m| m.value)
        .unwrap_or(0.0)
}

/// 一次投递记下的那些事实，按到达顺序留着。
#[derive(Default)]
struct Facts(Mutex<Vec<cog_core::FactEvent>>);

impl Facts {
    fn rows(&self) -> Vec<cog_core::IntentRow> {
        self.0
            .lock()
            .expect("lock")
            .iter()
            .filter_map(|event| match &event.payload {
                cog_core::EventPayload::IntentRecorded(row) => Some(row.clone()),
                _ => None,
            })
            .collect()
    }
}

#[async_trait]
impl cog_core::EventStore for Facts {
    fn writer(&self) -> &str {
        "agent-messaging-test"
    }

    fn next_event_id(&self) -> String {
        "FACTS00000000000000000001".into()
    }

    async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
        self.0.lock().expect("lock").push(event);
        Ok(())
    }
}

/// 同事之间说的那句话同时是一条意图，而且收件人拿到的消息自己带着那个身份：
/// 他派出去的活因此答得出「这是谁让我做的」，不必按时间或原文去猜。
#[tokio::test]
async fn a_colleague_message_lands_as_an_intent_and_carries_its_identity() {
    let backend = Arc::new(Recording::default());
    let facts = Arc::new(Facts::default());
    let tool = send_to_agent(
        backend.clone(),
        Arc::new(Roster::new(&["staff-2"])),
        None,
        Some(facts.clone()),
        None,
        None,
        usize::MAX,
    );
    let ToolImplementation::Native(handler) = tool.implementation else {
        panic!("send_to_agent is a native tool");
    };
    (handler)(serde_json::json!({
        "agent_id": "staff-2",
        "message": "把门禁的归属改回它判的那个对象",
    }))
    .await
    .expect("投递成功");

    let published = backend.published();
    assert_eq!(published.len(), 1, "一条消息只投一次");
    let message: InboxMessage = serde_json::from_slice(&published[0].1).expect("inbox wire form");
    let InboxMessage::Prompt { intent, .. } = message else {
        panic!("prompt 应投成 Prompt");
    };
    let intent = intent.expect("收件人要拿到这条消息的意图身份");

    let rows = facts.rows();
    assert_eq!(rows.len(), 1, "投递成功之后要有一条意图");
    let row = &rows[0];
    assert_eq!(row.event_id, intent, "消息带的到达 id 就是意图事件 id");
    assert_eq!(row.source, "agent");
    assert_eq!(row.addressed_to, "staff-2");
    assert_eq!(row.text, "把门禁的归属改回它判的那个对象");
    assert!(!intent.is_empty(), "到达 id 由写口发，不是空的");
}

/// 收件人那一侧真的用了消息带来的那个身份：`handle_inbox` 把 `intent` 交给
/// `prompt_for_intent`，不是丢掉它照旧 `prompt`。消息与意图两条各自都有用例，
/// 中间这一格不接线时两头的用例都还是绿的。
#[test]
fn the_resident_employee_hears_which_intent_the_message_is() {
    let source = include_str!("../src/agent.rs");
    assert!(
        source.contains("let out = self.prompt_for_intent(input, intent).await?;"),
        "handle_inbox 没有把消息上的意图身份交给运行"
    );
    assert!(
        include_str!("../../cogneva/src/conversation.rs")
            .contains("intent_triaged_events_with_delivers("),
        "这一轮收尾时没有写接手事实：派出去的活与这条到达因此接不上"
    );
}
