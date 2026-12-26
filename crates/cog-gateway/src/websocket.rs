use axum::extract::ws::{Message as WsMessage, WebSocket};
use futures::SinkExt;
use serde_json::Value;
use std::sync::Arc;

use crate::websocket_protocol::{event_channels, ClientMessage, ConnectionManager, ServerMessage};
use crate::GatewayState;
use cog_core::TraceContext;
use cog_core::{RawContext, RawMeta, RawPayload, RawRecord};

// cap: fixed — 挂在连接上的去重窗口：本地写路径与跨进程尾巴各自可能投递同一帧，
// 二者相差一张往返的网络延迟；窗口只需覆盖这几次在飞投递，不是容量旋钮
const LIVE_FACT_DEDUPE: usize = 64;

/// Where a server frame goes: straight to the socket for handlers that run on
/// the connection loop, or through the connection's outbound queue for
/// projection reads running in their own task.
#[async_trait::async_trait]
trait OutboundSink: Send {
    async fn send_text(
        &mut self,
        payload: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
}

#[async_trait::async_trait]
impl OutboundSink for WebSocket {
    async fn send_text(
        &mut self,
        payload: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.send(WsMessage::Text(payload.into())).await?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl OutboundSink for tokio::sync::mpsc::Sender<String> {
    async fn send_text(
        &mut self,
        payload: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.send(payload).await.map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "outbound channel closed").into()
        })
    }
}

/// Attributes every `op_error` a projection emits to that projection, without
/// threading the name through every read branch.
struct ProjectionOutbound {
    tx: tokio::sync::mpsc::Sender<String>,
    projection: String,
}

#[async_trait::async_trait]
impl OutboundSink for ProjectionOutbound {
    async fn send_text(
        &mut self,
        payload: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if payload.starts_with("{\"type\":\"op_error\"") {
            if let Ok(mut value) = serde_json::from_str::<Value>(&payload) {
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "projection".to_string(),
                        Value::String(self.projection.clone()),
                    );
                    let payload = serde_json::to_string(&value)?;
                    return self.tx.send_text(payload).await;
                }
            }
        }
        self.tx.send_text(payload).await
    }
}

fn websocket_record(
    stream: &str,
    direction: &str,
    raw: Value,
    trace_ctx: Option<&TraceContext>,
) -> RawRecord {
    let (trace_id, span_id) = match trace_ctx {
        Some(ctx) => (ctx.trace_id.clone(), Some(ctx.span_id.clone())),
        None => (uuid::Uuid::new_v4().to_string(), None),
    };
    RawRecord {
        meta: RawMeta {
            version: "1.0".into(),
            stream: stream.into(),
            recorded_at: chrono::Utc::now(),
            recorded_by: "cog-gateway".into(),
            sequence: 0,
            trace_id,
            span_id,
        },
        context: RawContext::default(),
        payload: RawPayload {
            direction: direction.into(),
            transport: "websocket".into(),
            format: Some("json".into()),
            raw,
        },
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

async fn send_server_message<S: OutboundSink + ?Sized>(
    socket: &mut S,
    msg: &ServerMessage,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let json = serde_json::to_string(msg)?;
    socket.send_text(json).await
}

async fn send_connected_event(
    socket: &mut WebSocket,
    connection_id: &str,
    conn_manager: &ConnectionManager,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let missed = conn_manager.get_missed_event_ids().await;
    let msg = ServerMessage::Connected {
        connection_id: connection_id.into(),
        server_time: now_iso(),
        missed_events: missed,
    };
    send_server_message(socket, &msg).await
}

/// 一条连接的来历：它自己叫什么、以谁的身份连着、从哪个客户端连上来。
///
/// 三格回答的是同一个问题，所以一起走——分行传只是把参数个数往上加，加到第八个
/// 时 clippy 会以「太多」判红，而它说的正是这件事：这些格子属于一个整体。三格里
/// 没有一格是多出来的：`id` 是这条连接自己的名字（订阅与事件分发按它找），
/// `user_id` 是握手时认出来的人（聊天花销记在他身上），`origin` 是客户端自报的
/// 我在哪儿（只回答名单上「这一行是谁开出来的会话」，不是认证主体）。
#[derive(Debug, Clone, Copy)]
struct Connection<'a> {
    id: &'a str,
    /// The person this connection authenticated as, from the verified token
    /// taken at upgrade. Chat spend is charged to it: the socket is the only
    /// place on the platform where a human's identity is established, so it is
    /// the only place a per-person ceiling can be enforced from.
    user_id: &'a str,
    origin: crate::chat::ClientOrigin<'a>,
    /// 令牌里带的工作区归属与管理员身份：固定 op 集的读写边界按它判。
    workspaces: &'a [String],
    admin: bool,
}

impl Connection<'_> {
    fn caller(&self) -> crate::fact_ops::Caller<'_> {
        crate::fact_ops::Caller {
            user_id: self.user_id,
            workspaces: self.workspaces,
            admin: self.admin,
        }
    }
}

/// 把这一轮放到后台跑起来。
///
/// 一轮对话可能要几十秒——绝不能挡住套接字这一圈（心跳与事件转发都在这条路上）。
/// 一句话与一条命令走的是同一条路：命令只是多带了一样东西（点了哪一个名字），
/// 回声、记录、停止与问人的通道都是共用的，所以这里是同一个出口。
#[allow(clippy::too_many_arguments)]
fn start_chat_turn(
    state: &Arc<GatewayState>,
    out_tx: &tokio::sync::mpsc::Sender<String>,
    conn: Connection<'_>,
    permissions: &Arc<crate::chat::PermissionChannel>,
    session_id: Option<String>,
    content: String,
    command: Option<crate::commands::Invocation>,
    attachments: Vec<cog_core::ChatAttachment>,
) {
    let state = state.clone();
    let session = session_id.unwrap_or_else(|| "default".into());
    let owner = conn.user_id.to_string();
    // 借用版活不过 spawn：来历里那两格先拷成自己的字符串，闭包里再借回去。
    let platform = conn.origin.platform.map(str::to_string);
    let device_id = conn.origin.device_id.map(str::to_string);
    // 这一轮说的是这一段对话的流；停止与续流都按会话找它（见 `chat_stream`）。
    let stream = state.chat_stream.clone();
    // 这一轮的问人通道就是这条连接：问句从这里出去，答案从 `permission_response`
    // 回来。模式取这一段对话当前那一格。
    let mode = permissions.mode(&session);
    let bridge: Arc<dyn crate::chat::PermissionBridge> =
        Arc::new(crate::chat::SocketPermissionBridge::new(
            session.clone(),
            out_tx.clone(),
            Arc::clone(permissions),
        ));
    tokio::spawn(async move {
        let origin = crate::chat::ClientOrigin {
            platform: platform.as_deref(),
            device_id: device_id.as_deref(),
        };
        crate::chat::run_chat_turn(
            state,
            stream,
            session,
            content,
            command,
            attachments,
            owner,
            origin,
            mode,
            Some(bridge),
        )
        .await;
    });
}

/// 这一句能不能落进 `session_id` 那段对话。不能时把原因作为一条回答发回这条
/// 连接——静默丢掉会让人以为说过了。
async fn refuses_session(
    state: &Arc<GatewayState>,
    out_tx: &tokio::sync::mpsc::Sender<String>,
    conn: Connection<'_>,
    session_id: Option<&str>,
    content: &str,
) -> bool {
    let Some(session) = session_id.filter(|s| !s.trim().is_empty()) else {
        // 没有会话号的那一句落进 `default`，与 `start_chat_turn` 用的是同一个默认。
        return false;
    };
    let Err(reason) = crate::sessions::speaks_here(state, session, conn.user_id).await else {
        return false;
    };
    // 回声与回答都发在这一段会话上：界面已经把这句画在屏幕上了，答在这里，
    // 读的人才知道它为什么没有下文。
    let user_mid = format!("user-{}", uuid::Uuid::new_v4());
    let assistant_mid = format!("assistant-{}", uuid::Uuid::new_v4());
    for (kind, inner) in [
        (
            "message.start",
            serde_json::json!({ "message_id": user_mid, "role": "user", "attachment": serde_json::Value::Null }),
        ),
        (
            "message.text_delta",
            serde_json::json!({ "message_id": user_mid, "delta": content }),
        ),
        ("message.end", serde_json::json!({ "message_id": user_mid })),
        (
            "message.start",
            serde_json::json!({ "message_id": assistant_mid, "role": "assistant", "attachment": serde_json::Value::Null }),
        ),
        (
            "message.text_delta",
            serde_json::json!({ "message_id": assistant_mid, "delta": reason }),
        ),
        (
            "message.end",
            serde_json::json!({ "message_id": assistant_mid }),
        ),
    ] {
        let frame = crate::websocket_protocol::ServerMessage::AgentEvent {
            event_id: uuid::Uuid::new_v4().to_string(),
            session_id: Some(session.to_string()),
            task_id: None,
            payload: serde_json::json!({
                "id": uuid::Uuid::new_v4().to_string(),
                "type": kind,
                "timestamp": now_iso(),
                "payload": inner,
            }),
            server_time: now_iso(),
        };
        let _ = out_tx
            .send(serde_json::to_string(&frame).unwrap_or_default())
            .await;
    }
    true
}

/// 把这条 socket 接上这一段对话的流（第一次接时顺带收一份快照）。
///
/// 没给会话号的那一句落进 `default`，与 [`start_chat_turn`] 用的是同一个默认——
/// 两处各算一遍，接上的那一段与跑起来的那一段就有可能不是一个。
fn watch_session(
    state: &Arc<GatewayState>,
    watched: &mut std::collections::HashSet<String>,
    session_id: Option<&str>,
    out_tx: &tokio::sync::mpsc::Sender<String>,
) {
    let session = session_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("default");
    if watched.insert(session.to_string()) {
        state.chat_stream.watch(session, out_tx.clone());
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_type_message<S: OutboundSink + ?Sized>(
    socket: &mut S,
    state: &Arc<GatewayState>,
    conn: Connection<'_>,
    text: &str,
    out_tx: &tokio::sync::mpsc::Sender<String>,
    // 每个派生投影只保留最新一发：切窗口或换人时，后发的请求取消仍在读的旧请求，
    // 避免更慢的旧响应晚到后覆盖新画面。任务句柄挂在连接上，连接断开即一起收掉。
    projection_tasks: &mut std::collections::HashMap<String, tokio::task::AbortHandle>,
    // 这条连接已经接上哪几段对话的流。接上就是「这一段的帧发到这条 socket」；
    // 同一条连接重复接同一段会多一条转发，每一帧都到两次，所以按会话去重。
    watched: &mut std::collections::HashSet<String>,
    // 这条连接上的权限通道：问句出去、答案回来都走它，模式按会话记在这里。
    permissions: &Arc<crate::chat::PermissionChannel>,
    // 这条连接订了哪些 kind 的事实（`None` 是没订）。实时帧按它过滤。
    fact_sub: &mut Option<Vec<String>>,
    // 已投给这条连接的事实身份：重放页与实时帧重叠时按它去重。
    seen_facts: &mut std::collections::VecDeque<String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let client_msg: ClientMessage = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(_) => {
            // 不是这一族的上行消息。套接字上只有这一族：曾经还有一套 `{"cmd": …}`
            // 的命令协议（ping / abort / status / list），两条路都在同一条连接上试，
            // 而那一套没有任何客户端发过——它要的四个能力 REST 全有。留着它，就等于
            // 让每条认不出的消息都多一次解析、多一条永远不会有人读的回执。
            return Err("not a type-based message".into());
        }
    };

    match client_msg {
        ClientMessage::Ping { timestamp, seq } => {
            let resp = ServerMessage::Pong {
                timestamp,
                seq,
                server_time: now_iso(),
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::Subscribe {
            channels,
            kinds,
            since,
            workspace,
            limit,
            projection,
            hours,
            params,
            ..
        } => {
            if !channels.is_empty() {
                let mgr = state
                    .connection_manager
                    .as_ref()
                    .ok_or("connection manager not available")?;
                let subscribed = mgr.subscribe(conn.id, &channels).await;
                let resp = ServerMessage::Subscribed {
                    channels: subscribed,
                    server_time: now_iso(),
                };
                send_server_message(socket, &resp).await?;
            }
            // 事实订阅：kind 过滤、游标续读、工作区边界；`channels` 为空是纯事实订阅。
            let wants_facts = !kinds.is_empty()
                || since.is_some()
                || workspace.is_some()
                || limit.is_some()
                || projection.is_some()
                || channels.is_empty();
            if wants_facts {
                let request = crate::fact_ops::SubscribeRequest {
                    kinds,
                    since,
                    workspace,
                    limit,
                };
                // 纯投影（不订事实）放到自己的任务里读：慢读只拖慢这一页，
                // 不堵这条连接上的聊天、心跳和其它投影。只有带 kinds/since/
                // workspace 的订阅才改动本连接的事实订阅状态。
                if let Some(name) = projection
                    .as_ref()
                    .filter(|_| {
                        request.kinds.is_empty()
                            && request.since.is_none()
                            && request.workspace.is_none()
                    })
                    .cloned()
                {
                    let state = state.clone();
                    let conn_id = conn.id.to_string();
                    let user_id = conn.user_id.to_string();
                    let workspaces = conn.workspaces.to_vec();
                    let admin = conn.admin;
                    let out = out_tx.clone();
                    if let Some(previous) = projection_tasks.remove(&name) {
                        previous.abort();
                    }
                    let projection = name.clone();
                    let task = tokio::spawn(async move {
                        let mut unused_fact_sub: Option<Vec<String>> = None;
                        let mut unused_seen_facts = std::collections::VecDeque::new();
                        let conn = Connection {
                            id: &conn_id,
                            user_id: &user_id,
                            origin: crate::chat::ClientOrigin {
                                platform: None,
                                device_id: None,
                            },
                            workspaces: &workspaces,
                            admin,
                        };
                        let mut out = ProjectionOutbound {
                            tx: out,
                            projection: projection.clone(),
                        };
                        if let Err(e) = subscribe_facts(
                            &mut out,
                            &state,
                            conn,
                            request,
                            &mut unused_fact_sub,
                            &mut unused_seen_facts,
                            Some(projection.clone()),
                            hours,
                            params,
                        )
                        .await
                        {
                            tracing::warn!(
                                projection = %projection,
                                connection = %conn_id,
                                error = %e,
                                "projection read failed to send"
                            );
                        }
                    });
                    projection_tasks.insert(name, task.abort_handle());
                } else {
                    subscribe_facts(
                        socket, state, conn, request, fact_sub, seen_facts, projection, hours,
                        params,
                    )
                    .await?;
                }
            }
        }
        ClientMessage::Append {
            kind,
            step,
            payload_version,
            attributes,
            task_id,
            causation_id,
            idempotency_key,
            session,
            workspace,
            ..
        } => {
            let Some(stream) = state.fact_stream.as_ref() else {
                send_op_error(
                    socket,
                    "not_wired",
                    "fact stream is not wired in this deployment",
                )
                .await?;
                return Ok(());
            };
            let request = crate::fact_ops::AppendRequest {
                kind,
                step,
                payload_version,
                attributes,
                task_id,
                causation_id,
                idempotency_key,
                session,
                workspace,
            };
            match crate::fact_ops::append_fact(stream, conn.caller(), request).await {
                Ok((outcome, fields)) => {
                    let receipt = ServerMessage::Receipt {
                        event_id: outcome.event_id,
                        created: outcome.created,
                        server_time: now_iso(),
                    };
                    send_server_message(socket, &receipt).await?;
                    if outcome.created {
                        let _ = state.fact_tx.send(fields);
                    }
                }
                Err(e) => send_op_error(socket, e.code, &e.message).await?,
            }
        }
        ClientMessage::Schema { .. } => {
            let resp = ServerMessage::Schema {
                entries: crate::fact_ops::schema_entries(),
                client_writable: crate::fact_ops::client_writable_kinds()
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
                server_time: now_iso(),
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::Unsubscribe { .. } => {
            *fact_sub = None;
            let resp = ServerMessage::Unsubscribed {
                server_time: now_iso(),
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::Readings { ids, .. } => {
            if !conn.admin {
                send_op_error(socket, "admin_required", "readings are operator-only").await?;
                return Ok(());
            }
            match crate::readings::read_readings(ids.as_deref()).await {
                Ok(page) => {
                    let resp = ServerMessage::Readings {
                        source: page.prometheus,
                        readings: serde_json::to_value(&page.readings).unwrap_or(Value::Null),
                        as_of: now_iso(),
                        server_time: now_iso(),
                    };
                    send_server_message(socket, &resp).await?;
                }
                Err(e) => send_op_error(socket, e.code(), &e.message()).await?,
            }
        }
        ClientMessage::Blob { key, .. } => {
            let (namespace, id) = match crate::fact_ops::parse_artifact_pointer(&key) {
                Ok(parts) => parts,
                Err(e) => {
                    send_op_error(socket, e.code, &e.message).await?;
                    return Ok(());
                }
            };
            if !crate::fact_ops::may_read_blob(conn.caller(), &namespace) {
                send_op_error(
                    socket,
                    "workspace_forbidden",
                    &format!("not a member of workspace: {namespace}"),
                )
                .await?;
                return Ok(());
            }
            let Some(backend) = state.memory_backend.as_ref() else {
                send_op_error(
                    socket,
                    "not_wired",
                    "memory backend is not wired in this deployment",
                )
                .await?;
                return Ok(());
            };
            match backend.get_raw(&namespace, &id).await {
                Ok(Some(raw)) => {
                    use base64::Engine as _;
                    let resp = ServerMessage::Blob {
                        key,
                        namespace,
                        id,
                        content_type: raw.content_type,
                        size: raw.payload.len(),
                        encoding: "base64".to_string(),
                        payload: base64::engine::general_purpose::STANDARD.encode(&raw.payload),
                        server_time: now_iso(),
                    };
                    send_server_message(socket, &resp).await?;
                }
                Ok(None) => {
                    send_op_error(socket, "blob_not_found", "no raw source at this pointer").await?
                }
                Err(e) => send_op_error(socket, "read_failed", &e.to_string()).await?,
            }
        }
        ClientMessage::Typing { .. } => {
            // Typing indicator is accepted but produces no response.
        }
        ClientMessage::ChatMessage {
            session_id,
            content,
            attachments,
            ..
        } => {
            let content = content.trim().to_string();
            // 带附件的这一句可以没有正文：一张截图配一句「这里错了」，图才是要说的
            // 那部分。两样都空才是没说话。
            if content.is_empty() && attachments.is_empty() {
                return Ok(());
            }
            // 别人的对话不进：这一句连循环都不交出去，只在屏幕上说明原因。
            if refuses_session(state, out_tx, conn, session_id.as_deref(), &content).await {
                return Ok(());
            }
            watch_session(state, watched, session_id.as_deref(), out_tx);
            start_chat_turn(
                state,
                out_tx,
                conn,
                permissions,
                session_id,
                content,
                None,
                attachments,
            );
        }
        ClientMessage::Command {
            session_id,
            name,
            arguments,
            attachments,
            ..
        } => {
            let invocation = crate::commands::Invocation { name, arguments };
            // 空名字不是一条命令，也不是一句话：什么都不说就是不说话。
            if invocation.line().trim() == "/" {
                return Ok(());
            }
            if refuses_session(
                state,
                out_tx,
                conn,
                session_id.as_deref(),
                &invocation.line(),
            )
            .await
            {
                return Ok(());
            }
            watch_session(state, watched, session_id.as_deref(), out_tx);
            // 命令这一路没有收件人：命令是这一屏自己的动作，不是对某个人说的话。
            start_chat_turn(
                state,
                out_tx,
                conn,
                permissions,
                session_id,
                invocation.line(),
                Some(invocation),
                attachments,
            );
        }
        ClientMessage::PermissionResponse {
            request_id,
            allow,
            reason,
            remember,
            ..
        } => {
            let answer = if allow {
                crate::chat::PermissionAnswer::Allow { always: remember }
            } else {
                crate::chat::PermissionAnswer::Deny {
                    reason: reason.unwrap_or_else(|| "人在对话框里拒绝了这一次执行。".into()),
                    always: remember,
                }
            };
            // 没人等这一问（重复的答案、或者那一轮已经被停掉）不是错误：那一问
            // 已经不在了，答案落地与否不改变任何结果。
            let delivered = permissions.answer(&request_id, answer);
            tracing::debug!(request = %request_id, delivered, "permission answer");
        }
        ClientMessage::PermissionMode {
            session_id, mode, ..
        } => {
            permissions.set_mode(&session_id, &mode);
        }
        ClientMessage::PermissionRules { session_id, .. } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            if let Some(conversation) = state.conversation.get().cloned() {
                let rules = conversation.permission_rules(conn.user_id, &session).await;
                let resp = ServerMessage::PermissionRules {
                    session_id: session,
                    rules,
                };
                send_server_message(socket, &resp).await?;
            }
        }
        ClientMessage::PermissionRuleRevoke {
            session_id,
            rule_id,
            ..
        } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            if let Some(conversation) = state.conversation.get().cloned() {
                let rules = conversation
                    .revoke_permission_rule(conn.user_id, &session, &rule_id)
                    .await;
                let resp = ServerMessage::PermissionRules {
                    session_id: session,
                    rules,
                };
                send_server_message(socket, &resp).await?;
            }
        }
        ClientMessage::OwnerMemory { .. } => {
            if let Some(conversation) = state.conversation.get().cloned() {
                let entries = conversation.owner_memory(conn.user_id).await;
                send_server_message(socket, &ServerMessage::OwnerMemory { entries }).await?;
            }
        }
        ClientMessage::OwnerMemoryWrite { text, .. } => {
            if let Some(conversation) = state.conversation.get().cloned() {
                let entries = conversation
                    .remember_owner_memory(conn.user_id, &text)
                    .await;
                send_server_message(socket, &ServerMessage::OwnerMemory { entries }).await?;
            }
        }
        ClientMessage::OwnerMemoryForget { id, .. } => {
            if let Some(conversation) = state.conversation.get().cloned() {
                let entries = conversation.forget_owner_memory(conn.user_id, &id).await;
                send_server_message(socket, &ServerMessage::OwnerMemory { entries }).await?;
            }
        }
        ClientMessage::ChatModel {
            session_id, model, ..
        } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            let catalogue = crate::chat_models::catalogue().await;
            let answer = |model: Option<String>, reason: Option<String>| ServerMessage::ChatModel {
                session_id: session.clone(),
                model,
                models: catalogue.models.clone(),
                configured: catalogue.configured,
                reason,
            };
            let Some(conversation) = state.conversation.get().cloned() else {
                let resp = answer(None, Some("这套部署没有接上对话面，换不了模型。".into()));
                send_server_message(socket, &resp).await?;
                return Ok(());
            };

            // 不带 `model` 是只读：界面上打开下拉框先问一次「现在用哪只、能选
            // 哪些」。读失败要说出来——画成「没选过」等于替人换了一只。
            let Some(wanted) = model.as_deref().map(str::trim) else {
                let resp = match conversation.chosen_model(conn.user_id, &session).await {
                    Ok(chosen) => answer(chosen, catalogue.reason.clone()),
                    Err(error) => answer(None, Some(format!("读不到这一段选的模型：{error}"))),
                };
                send_server_message(socket, &resp).await?;
                return Ok(());
            };

            // 换的是这一段对话的属性，所以先判这一段能不能由这个人改。
            if let Err(reason) = crate::sessions::speaks_here(state, &session, conn.user_id).await {
                let resp = answer(None, Some(reason));
                send_server_message(socket, &resp).await?;
                return Ok(());
            }

            // 空串是「改回默认」：清单列不出来的那一只不该靠它恢复，所以这一支
            // 不看清单。真要挑一只时，清单外的一律不收——收下来，下一轮就会用
            // 一只平台根本没配的模型发请求。
            let target = (!wanted.is_empty()).then_some(wanted);
            if let Some(target) = target {
                if !catalogue.offers(target) {
                    let reason = if catalogue.configured {
                        format!(
                            "清单里没有 `{target}` 这只模型，能选的是：{}。",
                            if catalogue.models.is_empty() {
                                "（清单是空的）".to_string()
                            } else {
                                catalogue.models.join("、")
                            }
                        )
                    } else {
                        catalogue
                            .reason
                            .clone()
                            .unwrap_or_else(|| "平台还没有配置任何模型。".into())
                    };
                    let resp = answer(None, Some(reason));
                    send_server_message(socket, &resp).await?;
                    return Ok(());
                }
            }

            let resp = match conversation
                .choose_model(conn.user_id, &session, target)
                .await
            {
                Ok(chosen) => answer(chosen, catalogue.reason.clone()),
                Err(error) => answer(None, Some(error)),
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::ChatCheckpoint {
            session_id,
            turn,
            apply,
            ..
        } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            let reply =
                |rows: Vec<crate::chat::CheckpointView>,
                 hidden: usize,
                 rewind: Option<crate::chat::RewindReport>,
                 reason: Option<String>| ServerMessage::ChatCheckpoint {
                    session_id: session.clone(),
                    rows,
                    hidden,
                    rewind,
                    reason,
                };
            // 读的人得是这一段的读者：检查点的清单里有路径，退回改的是那棵树。
            // 与说话、换模型、续流同一把尺子。
            if let Err(reason) = crate::sessions::speaks_here(state, &session, conn.user_id).await {
                send_server_message(socket, &reply(Vec::new(), 0, None, Some(reason))).await?;
                return Ok(());
            }
            let Some(conversation) = state.conversation.get().cloned() else {
                let reason = "这套部署没有接上对话面，看不见检查点。".to_string();
                send_server_message(socket, &reply(Vec::new(), 0, None, Some(reason))).await?;
                return Ok(());
            };
            let resp = match turn {
                None => match conversation.checkpoints(conn.user_id, &session).await {
                    Ok(list) => reply(list.rows, list.hidden, None, None),
                    Err(reason) => reply(Vec::new(), 0, None, Some(reason)),
                },
                Some(turn) => match conversation
                    .rewind(conn.user_id, &session, turn, apply)
                    .await
                {
                    Ok(report) => reply(Vec::new(), 0, Some(report), None),
                    Err(reason) => reply(Vec::new(), 0, None, Some(reason)),
                },
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::ChatSandboxBoundary { session_id, .. } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            let reply = |boundary: Option<cog_core::SandboxBoundary>, reason: Option<String>| {
                ServerMessage::ChatSandboxBoundary {
                    session_id: session.clone(),
                    boundary,
                    reason,
                }
            };
            // 边界里有工作树路径，属于这一段对话的家底：与说话、列检查点同一把尺子。
            if let Err(reason) = crate::sessions::speaks_here(state, &session, conn.user_id).await {
                send_server_message(socket, &reply(None, Some(reason))).await?;
                return Ok(());
            }
            let Some(conversation) = state.conversation.get().cloned() else {
                let reason = "这套部署没有接上对话面，说不清命令跑在哪里。".to_string();
                send_server_message(socket, &reply(None, Some(reason))).await?;
                return Ok(());
            };
            let resp = match conversation.sandbox_boundary(conn.user_id, &session).await {
                Ok(boundary) => reply(Some(boundary), None),
                Err(reason) => reply(None, Some(reason)),
            };
            send_server_message(socket, &resp).await?;
        }
        ClientMessage::ChatResume { session_id, .. } => {
            let session = session_id.unwrap_or_else(|| "default".into());
            // 续的是一段对话的流，所以先判这一段能不能给这个人看：不能就不接，
            // 也不回快照——别人的对话里在说什么，与他无关。
            if let Err(reason) = crate::sessions::speaks_here(state, &session, conn.user_id).await {
                tracing::debug!(session = %session, %reason, "chat resume refused");
                return Ok(());
            }
            // 这一条连接可能已经接在这一段上了（重发一次 resume 不是错）：
            // `watch_session` 按会话去重，避免同一条 socket 收到两份帧。
            watch_session(state, watched, Some(&session), out_tx);
        }
        ClientMessage::ChatCancel { session_id, .. } => {
            // 没有在跑的那一段上按停止不是错：用户可能刚好在上一轮结束的那一瞬
            // 按下去。这时什么都不发生，也不该有一条「取消失败」的帧——他真正
            // 关心的是屏幕上那一轮停了没有，而它已经停了。
            // 别人的对话停不了：停按会话寻址，而名册是整台部署共用的（见 E3），
            // 没有这一步，猜一个会话号就能掐掉别人正在跑的那一轮。
            match crate::sessions::speaks_here(state, &session_id, conn.user_id).await {
                Ok(()) => {
                    let stopped = state.chat_stream.running().cancel(&session_id);
                    tracing::debug!(session = %session_id, stopped, "chat cancel");
                }
                Err(reason) => {
                    tracing::debug!(session = %session_id, %reason, "chat cancel refused");
                }
            }
        }
    }

    Ok(())
}

/// Filter, record, and forward one agent event to this connection.
/// Returns false only when the socket itself is broken.
async fn forward_agent_event(
    socket: &mut WebSocket,
    state: &Arc<GatewayState>,
    connection_id: &str,
    trace_ctx: &TraceContext,
    event: &cog_core::AgentEvent,
) -> bool {
    // Channel filtering
    if let Some(ref mgr) = state.connection_manager {
        let channels = event_channels(event);
        if !mgr.should_deliver(connection_id, &channels).await {
            return true;
        }
    }

    let payload = match serde_json::to_string(event) {
        Ok(json) => json,
        Err(_) => return true,
    };

    // message_update fires per token delta; recording and raw-logging each one
    // would write-amplify the audit path by orders of magnitude. Stream
    // details are observable live and worthless as replay/audit entries.
    let is_stream_detail = matches!(event, cog_core::AgentEvent::MessageUpdate { .. });
    if !is_stream_detail {
        if let Ok(value) = serde_json::to_value(event) {
            // Record in global missed-events cache
            if let Some(ref mgr) = state.connection_manager {
                let event_id = uuid::Uuid::new_v4().to_string();
                mgr.record_event(event_id.clone(), value.clone()).await;
            }

            let record = websocket_record("session_raw", "outbound", value, Some(trace_ctx));
            if let Err(e) = state.raw_logger.write(record).await {
                tracing::warn!("RawLogger write failed (outbound): {}", e);
            }
        }
    }

    socket.send(WsMessage::Text(payload.into())).await.is_ok()
}

/// 这条通知是不是发给这条连接的。
///
/// 通知带收件人（`user_id`），而 `notification_tx` 是广播：每个打开的连接都
/// 会收到每一条。缺这一步，站内通知就成了把别人的通知推给所有人。空身份
/// 的连接一条都收不到——没有身份就没有收件人可以对。
fn addressed_to(notification: &cog_core::Notification, user_id: &str) -> bool {
    !user_id.is_empty() && notification.user_id == user_id
}

async fn send_op_error<S: OutboundSink + ?Sized>(
    socket: &mut S,
    code: &str,
    message: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let resp = ServerMessage::OpError {
        code: code.to_string(),
        message: message.to_string(),
        projection: None,
        server_time: now_iso(),
    };
    send_server_message(socket, &resp).await
}

/// 事实订阅：判权限、读一页历史、把订阅记在连接上（之后的实时帧按它过滤）。
///
/// 没有快照这种第二种形状：客户端从游标起的每一页都走这同一个 `subscribe`，
/// 直到 `more=false`（游标追平流头顶）为止；重连带最后一条 `event_id` 续读。
#[allow(clippy::too_many_arguments)]
async fn subscribe_facts<S: OutboundSink + ?Sized>(
    socket: &mut S,
    state: &Arc<GatewayState>,
    conn: Connection<'_>,
    request: crate::fact_ops::SubscribeRequest,
    fact_sub: &mut Option<Vec<String>>,
    seen_facts: &mut std::collections::VecDeque<String>,
    projection: Option<String>,
    hours: Option<i64>,
    params: Option<Value>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let Some(stream) = state.fact_stream.as_ref() else {
        send_op_error(
            socket,
            "not_wired",
            "fact stream is not wired in this deployment",
        )
        .await?;
        return Ok(());
    };
    let pure_projection = projection.is_some()
        && request.kinds.is_empty()
        && request.since.is_none()
        && request.workspace.is_none();
    let kinds = request.kinds.clone();
    let since = request.since.clone();
    let query = match crate::fact_ops::fact_query(conn.caller(), request) {
        Ok(query) => query,
        Err(e) => {
            send_op_error(socket, e.code, &e.message).await?;
            return Ok(());
        }
    };
    let workspaces = query.workspaces.clone().unwrap_or_default();
    if let Some(name) = projection {
        if let Err(e) = crate::fact_ops::validate_projection(&name) {
            send_op_error(socket, e.code, &e.message).await?;
            return Ok(());
        }
        // 派生投影帧：同一条事件流在 cursor 水位上的投影结构，只作为冷启动起点；
        // 随后同一连接继续收 cursor 之后的事实帧。
        let cursor = match stream.head().await {
            Ok(head) => head,
            Err(e) => {
                send_op_error(socket, "read_failed", &e.to_string()).await?;
                return Ok(());
            }
        };
        let rows: Vec<Value> = match name.as_str() {
            "workbench" => {
                let page = crate::workbench::read(state).await;
                vec![serde_json::to_value(page).unwrap_or(Value::Null)]
            }
            "processes" => match crate::processes::read_overview(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "capabilities" => {
                let page = crate::capabilities::read(state).await;
                vec![serde_json::to_value(page).unwrap_or(Value::Null)]
            }
            "output" => {
                let page = crate::output::read(state).await;
                vec![serde_json::to_value(page).unwrap_or(Value::Null)]
            }
            "progress" => match crate::progress::read_progress(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "plugins" => match crate::read_plugins(state).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "keys" => match crate::keys_api::read_keys(state).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "hooks" => match crate::hooks::read_hooks(state).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "hooks_health" => vec![crate::read_hooks_health(state)],
            "agents" => match crate::agents::read_roster_page(state).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "snapshots" => match crate::read_snapshots(state, query.limit).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "traces" => {
                let limit = query
                    .limit
                    .unwrap_or(cog_core::config::A2A_LIST_PAGE_SIZE as usize);
                match crate::read_traces(state, limit).await {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "governance_faces" => match crate::governance::read_faces(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "governance_drift" => match crate::governance::read_drift(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "governance_principles" => match crate::governance::read_principles(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "eval_datasets" => match crate::read_eval_datasets(state).await {
                Ok(page) => vec![page],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "action_plans" => match crate::action_plan::read_action_plans(state).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "eval_reports" => {
                match crate::eval_reports::read_eval_reports(state, query.limit).await {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "workspaces" => {
                let read = match state.workspace_store.as_ref() {
                    Some(store) => match store.read() {
                        Ok(map) => Ok(map
                            .values()
                            .map(|w| serde_json::to_value(w).unwrap_or(Value::Null))
                            .collect::<Vec<Value>>()),
                        Err(_) => Err(()),
                    },
                    None => Ok(Vec::new()),
                };
                match read {
                    Ok(rows) => vec![serde_json::json!({ "workspaces": rows })],
                    Err(()) => {
                        send_op_error(socket, "read_failed", "workspace lock poisoned").await?;
                        return Ok(());
                    }
                }
            }
            "delivery" => {
                let workloads = crate::cluster::cluster_deployments_handler().await.0;
                let builds = match crate::evolution::read_build_runs(state).await {
                    Ok(view) => view,
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                };
                let gate = crate::buildgate::build_gate_handler().await.0;
                let line = crate::source_line::source_line_handler().await.0;
                vec![serde_json::json!({
                    "workloads": workloads,
                    "builds": builds,
                    "gate": gate,
                    "line": line,
                })]
            }
            "active_alerts" => match crate::read_active_alerts_json(state).await {
                Some(page) => vec![page],
                None => {
                    send_op_error(socket, "not_wired", "alert store not configured").await?;
                    return Ok(());
                }
            },
            "changes_console" => {
                let combined: Result<Value, crate::error::ApiError> =
                    async {
                        // These eight reads feed one panel and do not depend on each
                        // other. Running them serially made the whole projection as
                        // slow as their sum; join them and keep the first failure.
                        let (
                            ledger,
                            funnel,
                            queue,
                            metrics,
                            events,
                            promo_switch,
                            promotions,
                            trend,
                        ) = tokio::join!(
                            crate::governance::read_changes(state),
                            crate::governance::read_funnel(state, 14),
                            crate::evolution::read_evolution_changes(state),
                            crate::evolution::read_evolution_metrics(state),
                            crate::evolution::read_evolution_events(state, 50),
                            crate::evolution::read_promotion_switch(state),
                            crate::evolution::read_promotions(state, 100),
                            crate::evolution::read_promotion_trend(state),
                        );
                        let ledger = ledger?;
                        let funnel = funnel?;
                        let queue = queue?;
                        let events = events?;
                        let promo_switch = promo_switch?;
                        let promotions = promotions?;
                        let trend = trend?;
                        Ok(serde_json::json!({
                            "ledger": ledger,
                            "funnel": funnel,
                            "queue": queue,
                            "metrics": metrics,
                            "events": events,
                            "promo_switch": promo_switch,
                            "promotions": promotions,
                            "trend": trend,
                        }))
                    }
                    .await;
                match combined {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "scm_status" => match crate::scm::read_status_for(conn.user_id).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "scm_log" => match crate::scm::read_log_for(conn.user_id, query.limit).await {
                Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                Err(e) => {
                    send_op_error(socket, "read_failed", &e.message).await?;
                    return Ok(());
                }
            },
            "token_console" => {
                let window = hours.unwrap_or(cog_core::day::HOURS_PER_DAY);
                let combined: Result<Value, crate::error::ApiError> = async {
                    // 四项互不依赖，并发读；累计是全史扫描，改为用户展开时按需读，
                    // 不再拖住首屏。
                    let (windows, usage, outcomes, account) = tokio::try_join!(
                        crate::observability::read_token_windows(state, window),
                        crate::observability::read_token_usage(state, window),
                        crate::observability::read_token_outcomes(state, window),
                        crate::observability::read_token_account(state, window),
                    )?;
                    Ok(serde_json::json!({
                        "windows": windows,
                        "usage": usage,
                        "outcomes": outcomes,
                        "account": account,
                    }))
                }
                .await;
                match combined {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "project_console" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("project_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "project_console needs params.project_id",
                    )
                    .await?;
                    return Ok(());
                };
                let caller = conn.caller();
                let combined: Result<Value, crate::error::ApiError> = async {
                    let board = crate::projects::read_project_board(state, caller, &id).await?;
                    let gantt = crate::projects::read_project_gantt(state, caller, &id).await?;
                    let evm = crate::projects::read_project_evm(state, caller, &id).await?;
                    Ok(serde_json::json!({
                        "project_id": id,
                        "board": board,
                        "gantt": gantt,
                        "evm": evm,
                    }))
                }
                .await;
                match combined {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "collaboration_graph" => {
                match crate::collaboration::read_collaboration_graph(state).await {
                    Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "task_collaboration" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("task_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "task_collaboration needs params.task_id",
                    )
                    .await?;
                    return Ok(());
                };
                match crate::collaboration::read_task_collaboration(state, &id).await {
                    Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "token_spend" => {
                let text_param = |name: &str| -> Option<String> {
                    params
                        .as_ref()
                        .and_then(|p| p.get(name))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                };
                let query = crate::observability::TokenSpendQuery {
                    hours: params
                        .as_ref()
                        .and_then(|p| p.get("hours"))
                        .and_then(|v| v.as_i64()),
                    since: text_param("since"),
                    until: text_param("until"),
                };
                match crate::observability::read_token_spend(state, &query).await {
                    Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "cluster_console" => {
                fn section<T: serde::Serialize>(
                    result: Result<T, crate::error::ApiError>,
                ) -> Value {
                    match result {
                        Ok(value) => serde_json::json!({
                            "data": serde_json::to_value(value).unwrap_or(Value::Null),
                            "error": null,
                        }),
                        Err(e) => serde_json::json!({ "data": null, "error": e.message }),
                    }
                }
                // The cluster panel's reads are independent. In particular the
                // supervisor health pass used to hold every other section
                // behind it, and two queue counters were read twice.
                let (overview, supervisor_status, supervisor_queue, components, topology, quota) = tokio::join!(
                    async {
                        section(
                            crate::observability::cluster_overview_handler(axum::extract::State(
                                state.clone(),
                            ))
                            .await
                            .map(|j| j.0),
                        )
                    },
                    async {
                        match state.supervisor.as_ref() {
                            None => serde_json::json!({
                                "data": null,
                                "error": "supervisor not configured",
                            }),
                            Some(supervisor) => {
                                let (pending_handoffs, health) = tokio::join!(
                                    supervisor.autonomous_pending_count(),
                                    supervisor.run_health_pass(),
                                );
                                section(crate::processes::health_report_from_reading(health).map(
                                    |report| crate::supervisor_status::SupervisorStatusSnapshot {
                                        cycle: state.supervisor_event_cache.cycle(),
                                        healthy_agents: report.healthy.len(),
                                        dead_agents: report.dead.len(),
                                        suspect_agents: report.suspect.len(),
                                        stuck_agents: report.stuck.len(),
                                        pending_handoffs,
                                        scheduler_paused: supervisor.gate().is_paused(),
                                        last_plan_emitted_at:
                                            state.supervisor_event_cache.last_plan_emitted_at(),
                                        timestamp: chrono::Utc::now(),
                                    },
                                ))
                            }
                        }
                    },
                    async {
                        match state.supervisor.as_ref() {
                            None => serde_json::json!({
                                "data": null,
                                "error": "supervisor not configured",
                            }),
                            Some(supervisor) => {
                                let (pending_handoffs, retry_count, dlq_reading, ready_reading) = tokio::join!(
                                    supervisor.autonomous_pending_count(),
                                    supervisor.autonomous_retry_count(),
                                    supervisor.orchestrator_dlq_len(),
                                    state.orchestrator.get_ready_tasks_checked(),
                                );
                                let dlq_count = crate::processes::dlq_len_from_reading(dlq_reading);
                                let ready_tasks = crate::tasks::task_rows_from_reading(
                                    ready_reading,
                                    "supervisor queue stats",
                                )
                                .map(|rows| rows.len());
                                match (dlq_count, ready_tasks) {
                                    (Ok(dlq_count), Ok(ready_tasks)) => {
                                        section(Ok(crate::supervisor_control::QueueStats {
                                            pending_handoffs,
                                            retry_count,
                                            dlq_count,
                                            ready_tasks,
                                            cycle: state.supervisor_event_cache.cycle(),
                                            scale_recommendation: state
                                                .supervisor_event_cache
                                                .scale_recommendation(),
                                            timestamp: chrono::Utc::now(),
                                        }))
                                    }
                                    (Err(e), _) | (_, Err(e)) => {
                                        serde_json::json!({ "data": null, "error": e.message })
                                    }
                                }
                            }
                        }
                    },
                    async { section(Ok(crate::cluster::cluster_components_handler().await.0)) },
                    async { section(Ok(crate::cluster::cluster_topology_handler().await.0)) },
                    async { section(Ok(crate::cluster::cluster_quota_handler().await.0)) },
                );
                let supervisor_gate = match state.supervisor.as_ref() {
                    None => serde_json::json!({
                        "data": null,
                        "error": "supervisor not configured",
                    }),
                    Some(supervisor) => section(Ok(crate::supervisor_control::GateStatus {
                        paused: supervisor.gate().is_paused(),
                        timestamp: chrono::Utc::now(),
                    })),
                };
                vec![serde_json::json!({
                    "overview": overview,
                    "supervisor_status": supervisor_status,
                    "supervisor_gate": supervisor_gate,
                    "supervisor_queue": supervisor_queue,
                    "components": components,
                    "topology": topology,
                    "quota": quota,
                })]
            }
            "event_history" => {
                let events = crate::observability::events_handler(
                    axum::extract::State(state.clone()),
                    axum::extract::Query(crate::observability::EventFilterQuery::default()),
                )
                .await;
                match events {
                    Ok(axum::Json(list)) => vec![serde_json::json!({
                        "data": list,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "backend_health" => match state.backend_health_probe.as_ref() {
                Some(probe) => {
                    let matrix = probe.probe().await;
                    vec![serde_json::json!({
                        "data": serde_json::to_value(matrix).unwrap_or(Value::Null),
                        "error": null,
                    })]
                }
                None => vec![serde_json::json!({
                    "data": null,
                    "error": "backend health probe not configured",
                })],
            },
            "change_timeline" => {
                let text_param = |name: &str| -> Option<String> {
                    params
                        .as_ref()
                        .and_then(|p| p.get(name))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                };
                let Some(kind) = text_param("kind") else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "change_timeline needs params.kind",
                    )
                    .await?;
                    return Ok(());
                };
                let Some(scope) = text_param("scope") else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "change_timeline needs params.scope",
                    )
                    .await?;
                    return Ok(());
                };
                let query = crate::governance::ChangeTimelineQuery {
                    kind,
                    scope,
                    literal: text_param("literal").unwrap_or_default(),
                    limit: params
                        .as_ref()
                        .and_then(|p| p.get("limit"))
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize),
                };
                match crate::governance::read_change_timeline(state, &query).await {
                    Ok(page) => vec![serde_json::to_value(page).unwrap_or(Value::Null)],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            "trace_detail" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("trace_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "trace_detail needs params.trace_id",
                    )
                    .await?;
                    return Ok(());
                };
                let Some(store) = state.trace_store.as_ref() else {
                    send_op_error(socket, "not_wired", "trace store not configured").await?;
                    return Ok(());
                };
                match store.load(&id).await {
                    Ok(Some(trace)) => {
                        vec![serde_json::to_value(trace).unwrap_or(Value::Null)]
                    }
                    Ok(None) => {
                        send_op_error(socket, "not_found", &format!("trace {id} not found"))
                            .await?;
                        return Ok(());
                    }
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.to_string()).await?;
                        return Ok(());
                    }
                }
            }
            "wiki_console" => {
                let workspace = conn.workspaces.first().map(String::as_str);
                vec![crate::wiki::read_wiki_console(state, workspace).await]
            }
            "wiki_document" => {
                let path = params
                    .as_ref()
                    .and_then(|p| p.get("path"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let Some(path) = path else {
                    send_op_error(socket, "invalid_params", "wiki_document needs params.path")
                        .await?;
                    return Ok(());
                };
                let workspace = conn.workspaces.first().map(String::as_str);
                match crate::wiki::read_wiki_document(state, workspace, &path).await {
                    Ok(Some(doc)) => vec![serde_json::json!({
                        "path": path,
                        "data": doc,
                        "error": null,
                    })],
                    Ok(None) => vec![serde_json::json!({
                        "path": path,
                        "data": null,
                        "error": format!("document not found: {path}"),
                    })],
                    Err(message) => vec![serde_json::json!({
                        "path": path,
                        "data": null,
                        "error": message,
                    })],
                }
            }
            "action_plan_detail" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "action_plan_detail needs params.id",
                    )
                    .await?;
                    return Ok(());
                };
                match crate::action_plan::read_action_plan(state, &id).await {
                    Ok(Some(plan)) => vec![serde_json::json!({
                        "id": id,
                        "data": plan,
                        "error": null,
                    })],
                    Ok(None) => vec![serde_json::json!({
                        "id": id,
                        "data": null,
                        "error": format!("action plan '{id}' not found"),
                    })],
                    Err(e) => vec![serde_json::json!({
                        "id": id,
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "eval_report_detail" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("report_id"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "eval_report_detail needs params.report_id",
                    )
                    .await?;
                    return Ok(());
                };
                match crate::read_eval_report(state, &id).await {
                    Ok(detail) => vec![serde_json::json!({
                        "report_id": id,
                        "data": detail,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "report_id": id,
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "projects_list" => {
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let cursor_raw = params
                    .as_ref()
                    .and_then(|p| p.get("cursor"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let cursor = cursor_raw.as_deref().and_then(|c| c.parse::<usize>().ok());
                let query = crate::projects::ListProjectsQuery { limit, cursor };
                let caller = conn.caller();
                match crate::projects::read_projects_for_caller(state, caller, &query).await {
                    Ok(page) => vec![serde_json::json!({
                        "key": cursor_raw.unwrap_or_default(),
                        "data": page,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "key": cursor_raw.unwrap_or_default(),
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "audit_events" => {
                let text = |name: &str| -> Option<String> {
                    params
                        .as_ref()
                        .and_then(|p| p.get(name))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                };
                let since = text("since")
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                    .map(|d| d.with_timezone(&chrono::Utc));
                let query = crate::audit::AuditQuery {
                    agent_id: text("agent_id"),
                    task_id: text("task_id"),
                    trigger_type: text("trigger_type"),
                    since,
                    limit: params
                        .as_ref()
                        .and_then(|p| p.get("limit"))
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(cog_core::config::A2A_LIST_PAGE_SIZE as usize),
                };
                match crate::audit::read_audit_events(state, &query).await {
                    Ok(rows) => vec![serde_json::json!({ "data": rows, "error": null })],
                    Err(e) => vec![serde_json::json!({ "data": null, "error": e.message })],
                }
            }
            "audit_stream" => {
                let text = |name: &str| -> Option<String> {
                    params
                        .as_ref()
                        .and_then(|p| p.get(name))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                };
                let query = crate::audit::AuditStreamQuery {
                    action: text("action"),
                    actor: text("actor"),
                    limit: params
                        .as_ref()
                        .and_then(|p| p.get("limit"))
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(cog_core::config::A2A_LIST_PAGE_SIZE as usize),
                };
                match crate::audit::read_audit_stream(state, &query).await {
                    Ok(page) => vec![serde_json::json!({ "data": page, "error": null })],
                    Err(e) => vec![serde_json::json!({ "data": null, "error": e.message })],
                }
            }
            "agent_conversation" => {
                let agent_id = params
                    .as_ref()
                    .and_then(|p| p.get("agent_id"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let Some(agent_id) = agent_id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "agent_conversation needs params.agent_id",
                    )
                    .await?;
                    return Ok(());
                };
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                match crate::agents::read_agent_conversation(state, &agent_id, limit).await {
                    Ok(page) => vec![serde_json::json!({
                        "agent_id": agent_id,
                        "data": page,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "agent_id": agent_id,
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "project_audit" => {
                let id = params
                    .as_ref()
                    .and_then(|p| p.get("project_id"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let Some(id) = id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "project_audit needs params.project_id",
                    )
                    .await?;
                    return Ok(());
                };
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_i64());
                let caller = conn.caller();
                match crate::projects::read_project_audit_for_caller(state, caller, &id, limit)
                    .await
                {
                    Ok(page) => vec![serde_json::json!({
                        "project_id": id,
                        "data": page,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "project_id": id,
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "chat_sessions" => {
                let caller = conn.caller();
                let owner = caller.user_id.trim();
                if owner.is_empty() {
                    send_op_error(socket, "unauthorized", "需要先登录才能列出自己的会话").await?;
                    return Ok(());
                }
                let search = params
                    .as_ref()
                    .and_then(|p| p.get("search"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(1, 200))
                    .unwrap_or(50);
                match crate::sessions::read_session_list(state, owner, search.as_deref(), limit)
                    .await
                {
                    Ok(data) => vec![serde_json::json!({ "data": data, "error": null })],
                    Err(message) => {
                        vec![serde_json::json!({ "data": null, "error": message })]
                    }
                }
            }
            "chat_messages" => {
                let session_id = params
                    .as_ref()
                    .and_then(|p| p.get("session_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let Some(session_id) = session_id else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "chat_messages needs params.session_id",
                    )
                    .await?;
                    return Ok(());
                };
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).clamp(1, 500))
                    .unwrap_or(200);
                let caller = conn.caller();
                match crate::sessions::read_session_transcript(
                    state,
                    caller.user_id,
                    &session_id,
                    limit,
                )
                .await
                {
                    Ok(data) => vec![serde_json::json!({
                        "session_id": session_id,
                        "data": data,
                        "error": null,
                    })],
                    Err(crate::sessions::TranscriptReadError::Unauthenticated) => {
                        vec![serde_json::json!({
                            "session_id": session_id,
                            "data": null,
                            "error": "需要先登录才能读一段对话的记录",
                        })]
                    }
                    Err(crate::sessions::TranscriptReadError::NotFound) => {
                        vec![serde_json::json!({
                            "session_id": session_id,
                            "data": null,
                            "error": "session_not_found",
                        })]
                    }
                    Err(crate::sessions::TranscriptReadError::Unavailable(message)) => {
                        vec![serde_json::json!({
                            "session_id": session_id,
                            "data": null,
                            "error": message,
                        })]
                    }
                }
            }
            "notifications" => {
                let caller = conn.caller();
                let owner = caller.user_id.trim();
                if owner.is_empty() {
                    send_op_error(socket, "unauthorized", "authentication required").await?;
                    return Ok(());
                }
                let unread_only = params
                    .as_ref()
                    .and_then(|p| p.get("unread_only"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                let cursor = params
                    .as_ref()
                    .and_then(|p| p.get("cursor"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                match crate::notifications::read_notifications(
                    state,
                    owner,
                    unread_only,
                    limit,
                    cursor,
                )
                .await
                {
                    Ok(data) => vec![serde_json::json!({ "data": data, "error": null })],
                    Err(message) => {
                        vec![serde_json::json!({ "data": null, "error": message })]
                    }
                }
            }
            "dataset_versions" => {
                let name = params
                    .as_ref()
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let Some(name) = name else {
                    send_op_error(
                        socket,
                        "invalid_params",
                        "dataset_versions needs params.name",
                    )
                    .await?;
                    return Ok(());
                };
                let limit = params
                    .as_ref()
                    .and_then(|p| p.get("limit"))
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .unwrap_or(20);
                match crate::datasets::read_dataset_versions(state, &name, limit).await {
                    Ok(data) => vec![serde_json::json!({
                        "name": name,
                        "data": data,
                        "error": null,
                    })],
                    Err(e) => vec![serde_json::json!({
                        "name": name,
                        "data": null,
                        "error": e.message,
                    })],
                }
            }
            "storage_console" => {
                let ns = conn
                    .workspaces
                    .first()
                    .cloned()
                    .unwrap_or_else(|| cog_core::DEFAULT_MEMORY_NAMESPACE.to_string());
                let prefix = params
                    .as_ref()
                    .and_then(|p| p.get("prefix"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let window_secs = params
                    .as_ref()
                    .and_then(|p| p.get("window_secs"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(cog_core::day::SECONDS_PER_MINUTE as u64);
                let combined: Result<Value, crate::error::ApiError> = async {
                    let raw =
                        crate::memory::read_raw_list(state, &ns, prefix.as_deref(), query.limit)
                            .await?;
                    let stats = crate::memory::read_stats(state).await?;
                    let timeline = crate::memory::read_metrics(state, window_secs).await?;
                    let logs = crate::raw_logs::read_raw_logs(state, query.limit).await?;
                    let schema = crate::memory::read_schema(state, &ns).await?;
                    let summary = crate::memory::read_summary(state, &ns).await?;
                    Ok(serde_json::json!({
                        "raw": raw,
                        "stats": stats,
                        "timeline": { "secs": window_secs, "metrics": timeline },
                        "logs": logs,
                        "schema": schema,
                        "summary": summary,
                    }))
                }
                .await;
                match combined {
                    Ok(page) => vec![page],
                    Err(e) => {
                        send_op_error(socket, "read_failed", &e.message).await?;
                        return Ok(());
                    }
                }
            }
            other => {
                send_op_error(
                    socket,
                    "unknown_projection",
                    &format!("unknown projection: {other}"),
                )
                .await?;
                return Ok(());
            }
        };
        let count = rows.len();
        if !pure_projection {
            *fact_sub = Some(kinds.clone());
        }
        let state_frame = ServerMessage::State {
            projection: name,
            cursor: cursor.clone(),
            rows,
            count,
            as_of: now_iso(),
            server_time: now_iso(),
        };
        send_server_message(socket, &state_frame).await?;
        if !pure_projection {
            let ack = ServerMessage::FactSubscribed {
                kinds,
                since: cursor.clone(),
                workspaces,
                count,
                cursor: cursor.clone(),
                head: cursor,
                more: false,
                server_time: now_iso(),
            };
            send_server_message(socket, &ack).await?;
        }
        return Ok(());
    }
    let head = match stream.head().await {
        Ok(head) => head,
        Err(e) => {
            send_op_error(socket, "read_failed", &e.to_string()).await?;
            return Ok(());
        }
    };
    let rows = match stream.read_facts(query).await {
        Ok(rows) => rows,
        Err(e) => {
            send_op_error(socket, "read_failed", &e.to_string()).await?;
            return Ok(());
        }
    };
    let count = rows.len();
    let cursor = rows
        .last()
        .map(|f| f.event_id.clone())
        .or_else(|| since.clone());
    // 先把订阅记上再发历史：读历史与收实时帧之间写入的事实不会漏；重叠的帧由
    // `seen_facts` 去重。
    *fact_sub = Some(kinds.clone());
    for fact in rows {
        seen_facts.push_back(fact.event_id.clone());
        if seen_facts.len() > LIVE_FACT_DEDUPE {
            seen_facts.pop_front();
        }
        let msg = ServerMessage::Fact {
            fact,
            server_time: now_iso(),
        };
        send_server_message(socket, &msg).await?;
    }
    let more = !crate::fact_ops::page_is_exhausted(count, cursor.as_deref(), head.as_deref());
    let ack = ServerMessage::FactSubscribed {
        kinds,
        since,
        workspaces,
        count,
        cursor,
        head,
        more,
        server_time: now_iso(),
    };
    send_server_message(socket, &ack).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_socket(
    mut socket: WebSocket,
    state: Arc<GatewayState>,
    user_id: String,
    workspaces: Vec<String>,
    admin: bool,
    device_id: Option<String>,
    platform: Option<String>,
    app_version: Option<String>,
    trace_ctx: TraceContext,
) {
    let connection_id = uuid::Uuid::new_v4().to_string();
    let mut rx = state.event_tx.subscribe();
    let mut task_rx = state.subscribe_task_events();
    let mut notif_rx = state.notification_tx.subscribe();
    // 这条连接订了哪些 kind 的事实；`None` 是没订。实时帧从同一个广播收。
    let mut fact_rx = state.fact_tx.subscribe();
    let mut fact_sub: Option<Vec<String>> = None;
    let mut projection_tasks: std::collections::HashMap<String, tokio::task::AbortHandle> =
        std::collections::HashMap::new();
    // 同一条事实可能从本地写路径与尾巴各到一次（这个进程刚 append 的那一条）：
    // 按 event_id 去重，订阅者不会收到两帧相同的事实。
    let mut seen_facts: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    // Outbound queue for messages produced outside the event broadcast (e.g.
    // chat replies from spawned LLM tasks).
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<String>(32);
    // 这条连接接上了哪几段对话的流。断线重连上来的是一条新连接，它的这一格是
    // 空的——所以它会重新接一次，并且先收到一份快照（见 `chat_stream`）。
    let mut watched: std::collections::HashSet<String> = std::collections::HashSet::new();
    // 这条连接上的权限通道：一段对话一格模式，一行问题一个等待位。
    let permissions = Arc::new(crate::chat::PermissionChannel::new());

    // Register connection and send "connected" event.
    if let Some(ref mgr) = state.connection_manager {
        mgr.register(
            connection_id.clone(),
            user_id.clone(),
            device_id.clone(),
            platform.clone(),
            app_version,
        )
        .await;

        if let Err(e) = send_connected_event(&mut socket, &connection_id, mgr).await {
            tracing::warn!(
                "Failed to send connected event for {}: {}",
                connection_id,
                e
            );
        }
    }

    // Server-side heartbeat: send ping every websocket_timeout_secs to keep connection alive
    // and detect dead peers.  First tick is delayed so it does not race
    // with the initial "connected" event.
    // 0 在这里不是「不心跳」：零周期的定时器构造即 panic，所以读侧把 0 换成内置值。
    let ws_timeout = std::time::Duration::from_secs(
        state
            .config
            .read()
            .unwrap()
            .effective_websocket_heartbeat_secs(),
    );
    let mut heartbeat =
        tokio::time::interval_at(tokio::time::Instant::now() + ws_timeout, ws_timeout);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // Client inactivity timeout: disconnect after websocket_inactivity_timeout_secs of no messages
    // (spec section 2.1).
    let inactivity_timeout = std::time::Duration::from_secs(
        state
            .config
            .read()
            .unwrap()
            .effective_websocket_inactivity_timeout_secs(),
    );
    let mut last_activity = tokio::time::Instant::now();

    loop {
        tokio::select! {
            Ok(event) = rx.recv() => {
                last_activity = tokio::time::Instant::now();
                if !forward_agent_event(&mut socket, &state, &connection_id, &trace_ctx, &event).await {
                    break;
                }
            }
            // Task lifecycle events are translated at this edge (same shape
            // and channel filtering as agent events) — no re-injection into
            // the agent bus.
            Ok(task_event) = task_rx.recv() => {
                last_activity = tokio::time::Instant::now();
                let event = crate::websocket_protocol::task_event_as_status_change(&task_event);
                if !forward_agent_event(&mut socket, &state, &connection_id, &trace_ctx, &event).await {
                    break;
                }
            }
            Ok(notification) = notif_rx.recv() => {
                // 广播通道发给每条连接，收件人写在通知里；不过滤就是把所有人
                // 的通知群发给每个登录用户。别人的通知不算这条连接的活跃。
                if !addressed_to(&notification, &user_id) {
                    continue;
                }
                last_activity = tokio::time::Instant::now();
                let msg = crate::websocket_protocol::ServerMessage::Notification {
                    event_id: notification.id.clone(),
                    payload: serde_json::to_value(&notification).unwrap_or_default(),
                    server_time: now_iso(),
                };
                if let Err(e) = send_server_message(&mut socket, &msg).await {
                    tracing::warn!(
                        "Failed to send notification over WebSocket for {}: {}",
                        connection_id, e
                    );
                    break;
                }
            }
            Some(outbound) = out_rx.recv() => {
                last_activity = tokio::time::Instant::now();
                if socket.send(WsMessage::Text(outbound.into())).await.is_err() {
                    break;
                }
            }
            // 本进程刚写进流的事实：只推给订了事实、且按同一条可见性规则读得到的连接。
            Ok(fact) = fact_rx.recv() => {
                let caller = crate::fact_ops::Caller {
                    user_id: &user_id,
                    workspaces: &workspaces,
                    admin,
                };
                if seen_facts.contains(&fact.event_id) {
                    continue;
                }
                if let Some(kinds) = fact_sub.as_ref() {
                    if crate::fact_ops::fact_visible(caller, kinds, &fact) {
                        seen_facts.push_back(fact.event_id.clone());
                        if seen_facts.len() > LIVE_FACT_DEDUPE {
                            seen_facts.pop_front();
                        }
                        let msg = ServerMessage::Fact {
                            fact,
                            server_time: now_iso(),
                        };
                        if send_server_message(&mut socket, &msg).await.is_err() {
                            break;
                        }
                    }
                }
            }
            _ = heartbeat.tick() => {
                if socket.send(WsMessage::Ping(vec![].into())).await.is_err() {
                    tracing::debug!("Heartbeat ping failed for {}; closing.", connection_id);
                    break;
                }
            }
            _ = tokio::time::sleep_until(last_activity + inactivity_timeout) => {
                tracing::info!("Connection {} inactive for 90s; closing.", connection_id);
                break;
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Ok(WsMessage::Ping(data)))
                        if socket.send(WsMessage::Pong(data.clone())).await.is_err() =>
                    {
                        break;
                    }
                    Some(Ok(WsMessage::Text(text))) => {
                        tracing::debug!("WebSocket received: {}", text);

                        last_activity = tokio::time::Instant::now();

                        let raw = match serde_json::from_str::<Value>(&text) {
                            Ok(json) => json,
                            Err(_) => Value::String(text.to_string()),
                        };
                        let record = websocket_record("transport_raw", "inbound", raw, Some(&trace_ctx));
                        if let Err(e) = state.raw_logger.write(record).await {
                            tracing::warn!("RawLogger write failed (inbound): {}", e);
                        }

                        if let Err(e) =
                            handle_type_message(
                                &mut socket,
                                &state,
                                Connection {
                                    id: &connection_id,
                                    user_id: &user_id,
                                    origin: crate::chat::ClientOrigin {
                                        platform: platform.as_deref(),
                                        device_id: device_id.as_deref(),
                                    },
                                    workspaces: &workspaces,
                                    admin,
                                },
                                &text,
                                &out_tx,
                                &mut projection_tasks,
                                &mut watched,
                                &permissions,
                                &mut fact_sub,
                                &mut seen_facts,
                            )
                            .await
                        {
                            tracing::debug!("WebSocket message not handled: {}", e);
                        }
                    }
                    Some(Ok(WsMessage::Pong(_))) => {
                        last_activity = tokio::time::Instant::now();
                    }
                    _ => {}
                }
            }
        }
    }

    for task in projection_tasks.into_values() {
        task.abort();
    }

    // Graceful close: attempt to send close frame before dropping.
    cog_core::ignore_lost!(socket.close().await);

    if let Some(ref mgr) = state.connection_manager {
        mgr.unregister(&connection_id).await;
    }
}

#[cfg(test)]
mod tests {
    use super::addressed_to;
    use chrono::Utc;

    fn notification_for(user_id: &str) -> cog_core::Notification {
        cog_core::Notification {
            id: uuid::Uuid::new_v4().to_string(),
            user_id: user_id.to_string(),
            ntype: cog_core::NotificationType::System,
            title: "t".into(),
            body: "b".into(),
            is_read: false,
            created_at: Utc::now(),
            read_at: None,
        }
    }

    #[test]
    fn a_notification_reaches_only_its_recipient() {
        let alice = notification_for("alice");
        assert!(addressed_to(&alice, "alice"));
        assert!(!addressed_to(&alice, "bob"));
        // 身份为空的连接不在收件人名单上：它对不上任何人，也不该收到所有人。
        assert!(!addressed_to(&alice, ""));
        assert!(!addressed_to(&notification_for(""), "alice"));
    }
}
