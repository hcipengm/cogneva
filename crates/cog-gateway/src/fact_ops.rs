//! 网关固定 op 集里与事实流有关的那几个：`schema`、`append`、`subscribe`、`unsubscribe`。
//!
//! 场景由 `(kind, step)` 区分，是数据不是路由：这里不认任何具体业务 kind 的形状，
//! 只做边界——身份、调用方能不能写这种 kind、能不能读这个工作区、信封检查、
//! 幂等回执、游标续读。新增一种事实只注册它的载荷与 UI 折叠，不在这里加分支。

use std::sync::Arc;

use cog_core::{AppendOutcome, EnvelopeFields, FactQuery, FactStream};

/// 调用方：认证主体与它带的工作区。
#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub user_id: &'a str,
    pub workspaces: &'a [String],
    pub admin: bool,
}

/// 调用方（非管理员）可以直接 append 的 kind。
///
/// 其余 kind 由员工/平台写入：按 kind 的写者判调用方类别，客户端不能替它们写。
/// 这里只收真正由客户端产生的事实——加一个进来就是一次有意的放宽。
pub const CLIENT_WRITABLE_KINDS: &[&str] = &["intent_received"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpError {
    pub code: &'static str,
    pub message: String,
}

impl OpError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// 一次 `append` 请求里边界要看的那些字段。
#[derive(Debug, Clone)]
pub struct AppendRequest {
    pub kind: String,
    pub step: String,
    pub payload_version: Option<i32>,
    pub attributes: serde_json::Value,
    pub task_id: Option<String>,
    pub causation_id: Option<String>,
    pub idempotency_key: Option<String>,
    pub session: Option<String>,
    pub workspace: Option<String>,
}

/// 一次事实订阅请求。
#[derive(Debug, Clone, Default)]
pub struct SubscribeRequest {
    pub kinds: Vec<String>,
    pub since: Option<String>,
    pub workspace: Option<String>,
    pub limit: Option<usize>,
}

/// 事实注册表：每种 `(kind, step, payload_version)` 的载荷字段，以及已知的 kind 全集
/// 与调用方能写的 kind。读的是 `cog-core` 那份目录，不在这里再写一份。
pub fn schema_entries() -> serde_json::Value {
    let payloads: Vec<serde_json::Value> = cog_core::PAYLOAD_CATALOG
        .iter()
        .map(|entry| {
            let fields: Vec<serde_json::Value> = entry
                .fields
                .iter()
                .map(|(name, meaning)| serde_json::json!({"name": name, "meaning": meaning}))
                .collect();
            serde_json::json!({
                "kind": entry.kind,
                "step": entry.step,
                "version": entry.version,
                "fields": fields,
            })
        })
        .collect();
    serde_json::json!({
        "known_kinds": cog_core::KINDS,
        "payloads": payloads,
    })
}

/// 调用方能不能读这个工作区里的事实。
fn may_read_workspace(caller: Caller<'_>, workspace: Option<&str>) -> bool {
    match workspace {
        None if caller.admin => true,
        // 没有工作区归属的事实（平台自己的）只对管理员可见：看不到归属的行
        // 不该因为留在空列里就漏进某个租户的订阅。
        None => false,
        Some(ws) => caller.admin || caller.workspaces.iter().any(|owned| owned == ws),
    }
}

/// 把一次订阅请求变成读查询，并在这里判权限与 kind 名。
pub fn fact_query(caller: Caller<'_>, request: SubscribeRequest) -> Result<FactQuery, OpError> {
    for kind in &request.kinds {
        if !cog_core::is_known_kind(kind) {
            return Err(OpError::new(
                "unknown_kind",
                format!("unknown fact kind: {kind}"),
            ));
        }
    }
    let workspaces = match request.workspace.as_deref() {
        Some(ws) => {
            if !may_read_workspace(caller, Some(ws)) {
                return Err(OpError::new(
                    "workspace_forbidden",
                    format!("not a member of workspace: {ws}"),
                ));
            }
            Some(vec![ws.to_string()])
        }
        None if caller.admin => None,
        None => Some(caller.workspaces.to_vec()),
    };
    Ok(FactQuery {
        since: request.since,
        kinds: request.kinds,
        workspaces,
        limit: request.limit,
    })
}

/// 一条实时帧要不要推给这条连接的订阅者：与 [`fact_query`] 同一条可见性规则。
pub fn fact_visible(caller: Caller<'_>, kinds: &[String], fact: &EnvelopeFields) -> bool {
    if !kinds.is_empty() && !kinds.iter().any(|kind| kind == &fact.kind) {
        return false;
    }
    may_read_workspace(caller, fact.workspace.as_deref())
}

/// 当前已有投影的快照名。新增一份投影时在这里登记，不新增 endpoint。
pub const SNAPSHOT_PROJECTIONS: &[&str] = &["tasks"];

/// 一次 `snapshot` 请求的规格与工作区范围：投影名（缺省 `tasks`）与调用方能读的工作区。
pub fn snapshot_scope(
    caller: Caller<'_>,
    projection: Option<&str>,
    workspace: Option<&str>,
) -> Result<(String, Option<Vec<String>>), OpError> {
    let name = projection.unwrap_or("tasks");
    if !SNAPSHOT_PROJECTIONS.contains(&name) {
        return Err(OpError::new(
            "unknown_projection",
            format!("unknown snapshot projection: {name}"),
        ));
    }
    let workspaces = match workspace {
        Some(ws) => {
            if !may_read_workspace(caller, Some(ws)) {
                return Err(OpError::new(
                    "workspace_forbidden",
                    format!("not a member of workspace: {ws}"),
                ));
            }
            Some(vec![ws.to_string()])
        }
        None if caller.admin => None,
        None => Some(caller.workspaces.to_vec()),
    };
    Ok((name.to_string(), workspaces))
}

/// 一行投影落不落在这次快照的范围里：没有工作区归属的行只给不限定范围的读（管理员）。
pub fn in_workspace_scope(row_workspace: Option<&str>, workspaces: &Option<Vec<String>>) -> bool {
    match workspaces {
        None => true,
        Some(list) => row_workspace.is_some_and(|ws| list.iter().any(|owned| owned == ws)),
    }
}

/// 拼信封并过边界：身份、kind 白名单、工作区归属、载荷形状。
/// 幂等键没给就用事件 id（等于不去重）。
pub fn build_envelope(
    stream: &dyn FactStream,
    caller: Caller<'_>,
    request: AppendRequest,
) -> Result<EnvelopeFields, OpError> {
    if caller.user_id.is_empty() {
        return Err(OpError::new(
            "unauthenticated",
            "no identity on this connection",
        ));
    }
    if request.kind.trim().is_empty() || request.step.trim().is_empty() {
        return Err(OpError::new(
            "invalid_envelope",
            "kind and step are required",
        ));
    }
    if !cog_core::is_known_kind(&request.kind) {
        return Err(OpError::new(
            "unknown_kind",
            format!("unknown fact kind: {}", request.kind),
        ));
    }
    if !caller.admin && !CLIENT_WRITABLE_KINDS.contains(&request.kind.as_str()) {
        return Err(OpError::new(
            "kind_not_writable",
            format!(
                "kind {} is not writable by clients; it is written by agents or the platform",
                request.kind
            ),
        ));
    }
    if let Some(ws) = request.workspace.as_deref() {
        if !may_read_workspace(caller, Some(ws)) {
            return Err(OpError::new(
                "workspace_forbidden",
                format!("not a member of workspace: {ws}"),
            ));
        }
    }
    if !request.attributes.is_object() {
        return Err(OpError::new(
            "invalid_attributes",
            "attributes must be a JSON object",
        ));
    }
    let event_id = stream.next_event_id();
    let idempotency_key = request.idempotency_key.unwrap_or_else(|| event_id.clone());
    Ok(EnvelopeFields {
        event_id,
        at: chrono::Utc::now(),
        kind: request.kind,
        step: request.step,
        payload_version: request
            .payload_version
            .unwrap_or(cog_core::FIRST_PAYLOAD_VERSION),
        agent_id: caller.user_id.to_string(),
        task_id: request.task_id,
        causation_id: request.causation_id,
        idempotency_key,
        session: request.session,
        workspace: request.workspace,
        writer: stream.writer().to_string(),
        attributes: request.attributes.to_string(),
    })
}

/// 追加一条事实；回执只带 `event_id` 与「这次是不是新写的」，信封一起回去
/// 让实时订阅者拿到刚落下的那一条。
pub async fn append_fact(
    stream: &Arc<dyn FactStream>,
    caller: Caller<'_>,
    request: AppendRequest,
) -> Result<(AppendOutcome, EnvelopeFields), OpError> {
    let fields = build_envelope(stream.as_ref(), caller, request)?;
    let outcome = stream
        .append_fact(fields.clone())
        .await
        .map_err(|e| OpError::new("append_failed", e.to_string()))?;
    Ok((outcome, fields))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use cog_core::{AppendOutcome, SFResult};
    use std::sync::Mutex;

    /// 一份只活在内存里的流：测的是边界与游标语义，不是 SQL。
    #[derive(Default)]
    struct MemoryStream {
        facts: Mutex<Vec<EnvelopeFields>>,
    }

    #[async_trait]
    impl FactStream for MemoryStream {
        fn writer(&self) -> &str {
            "test-gateway"
        }
        fn next_event_id(&self) -> String {
            let guard = self.facts.lock().unwrap();
            format!("evt-{}", guard.len() + 1)
        }
        async fn append_fact(&self, fields: EnvelopeFields) -> SFResult<AppendOutcome> {
            let mut guard = self.facts.lock().unwrap();
            if let Some(existing) = guard
                .iter()
                .find(|f| f.idempotency_key == fields.idempotency_key)
            {
                return Ok(AppendOutcome {
                    event_id: existing.event_id.clone(),
                    created: false,
                });
            }
            let id = fields.event_id.clone();
            guard.push(fields);
            Ok(AppendOutcome {
                event_id: id,
                created: true,
            })
        }
        async fn read_facts(&self, query: FactQuery) -> SFResult<Vec<EnvelopeFields>> {
            let guard = self.facts.lock().unwrap();
            let start = match query.since.as_deref() {
                Some(cursor) => guard
                    .iter()
                    .position(|f| f.event_id == cursor)
                    .map(|i| i + 1)
                    .unwrap_or(guard.len()),
                None => 0,
            };
            let rows: Vec<EnvelopeFields> = guard
                .iter()
                .skip(start)
                .filter(|f| query.kinds.is_empty() || query.kinds.contains(&f.kind))
                .filter(|f| match &query.workspaces {
                    None => true,
                    Some(list) => f
                        .workspace
                        .as_ref()
                        .is_some_and(|ws| list.iter().any(|x| x == ws)),
                })
                .cloned()
                .collect();
            Ok(match query.limit {
                Some(n) => rows.into_iter().take(n).collect(),
                None => rows,
            })
        }
    }

    fn request(kind: &str, workspace: Option<&str>, key: Option<&str>) -> AppendRequest {
        AppendRequest {
            kind: kind.into(),
            step: "received".into(),
            payload_version: None,
            attributes: serde_json::json!({"text": "hi"}),
            task_id: None,
            causation_id: None,
            idempotency_key: key.map(str::to_string),
            session: None,
            workspace: workspace.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn an_admin_can_append_any_known_kind_and_a_client_only_its_own() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let workspaces = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &workspaces,
            admin: true,
        };
        let client = Caller {
            user_id: "u-client",
            workspaces: &workspaces,
            admin: false,
        };
        let ok = append_fact(
            &stream,
            admin,
            request("task.transitioned", Some("ws-a"), None),
        )
        .await
        .expect("admin may write a task transition");
        assert!(ok.0.created);
        let refused = append_fact(
            &stream,
            client,
            request("task.transitioned", Some("ws-a"), None),
        )
        .await
        .expect_err("a client may not impersonate an agent fact");
        assert_eq!(refused.code, "kind_not_writable");
        let written = append_fact(
            &stream,
            client,
            request("intent_received", Some("ws-a"), Some("k-1")),
        )
        .await
        .expect("a client may record its own intent");
        assert!(written.0.created);
    }

    #[tokio::test]
    async fn the_same_idempotency_key_returns_the_same_event_id() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let workspaces = vec!["ws-a".to_string()];
        let client = Caller {
            user_id: "u-client",
            workspaces: &workspaces,
            admin: false,
        };
        let first = append_fact(
            &stream,
            client,
            request("intent_received", Some("ws-a"), Some("same-key")),
        )
        .await
        .unwrap();
        let second = append_fact(
            &stream,
            client,
            request("intent_received", Some("ws-a"), Some("same-key")),
        )
        .await
        .unwrap();
        assert_eq!(first.0.event_id, second.0.event_id);
        assert!(first.0.created && !second.0.created);
        let stored = stream.read_facts(FactQuery::default()).await.unwrap();
        assert_eq!(stored.len(), 1, "a retry does not write a second fact");
    }

    #[tokio::test]
    async fn unknown_kind_and_non_object_attributes_are_refused_before_anything_is_written() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let workspaces = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &workspaces,
            admin: true,
        };
        let unknown = append_fact(&stream, admin, request("no_such_kind", Some("ws-a"), None))
            .await
            .unwrap_err();
        assert_eq!(unknown.code, "unknown_kind");
        let mut bad = request("task.transitioned", Some("ws-a"), None);
        bad.attributes = serde_json::json!(["not", "an", "object"]);
        let refused = append_fact(&stream, admin, bad).await.unwrap_err();
        assert_eq!(refused.code, "invalid_attributes");
        assert!(stream
            .read_facts(FactQuery::default())
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_subscriber_only_reads_its_own_workspace_and_can_continue_from_a_cursor() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let all = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &all,
            admin: true,
        };
        let ws_b_only = vec!["ws-b".to_string()];
        let outsider = Caller {
            user_id: "u-b",
            workspaces: &ws_b_only,
            admin: false,
        };
        let a = append_fact(
            &stream,
            admin,
            request("task.transitioned", Some("ws-a"), None),
        )
        .await
        .unwrap();
        let b = append_fact(
            &stream,
            admin,
            request("task.transitioned", Some("ws-b"), None),
        )
        .await
        .unwrap();
        // A workspace-A member cannot read workspace B, neither explicitly nor by default.
        let explicit = fact_query(
            Caller {
                user_id: "u-a",
                workspaces: &all,
                admin: false,
            },
            SubscribeRequest {
                workspace: Some("ws-b".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(explicit.code, "workspace_forbidden");
        // ws-b 的成员只读得到 ws-b 的那一条。
        let query = fact_query(outsider, SubscribeRequest::default()).unwrap();
        let rows = stream.read_facts(query).await.unwrap();
        assert_eq!(
            rows.iter().map(|f| f.event_id.as_str()).collect::<Vec<_>>(),
            vec![b.0.event_id.as_str()]
        );
        // 续读：从 a 之后读，只剩 b。
        let query = fact_query(
            admin,
            SubscribeRequest {
                since: Some(a.0.event_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let rows = stream.read_facts(query).await.unwrap();
        assert_eq!(
            rows.iter().map(|f| f.event_id.as_str()).collect::<Vec<_>>(),
            vec![b.0.event_id.as_str()]
        );
    }

    #[tokio::test]
    async fn live_frames_follow_the_same_visibility_and_kind_filter() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let all = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &all,
            admin: true,
        };
        let out = append_fact(
            &stream,
            admin,
            request("task.transitioned", Some("ws-a"), None),
        )
        .await
        .unwrap();
        let fact = &stream.read_facts(FactQuery::default()).await.unwrap()[0];
        let kinds = vec!["task.transitioned".to_string()];
        let a_member = Caller {
            user_id: "u-a",
            workspaces: &all,
            admin: false,
        };
        assert!(fact_visible(a_member, &kinds, fact));
        let b_member = Caller {
            user_id: "u-b",
            workspaces: &["ws-b".to_string()],
            admin: false,
        };
        assert!(!fact_visible(b_member, &kinds, fact));
        let other_kind = vec!["llm_call".to_string()];
        assert!(!fact_visible(a_member, &other_kind, fact));
        assert_eq!(fact.event_id, out.0.event_id);
    }

    #[test]
    fn the_schema_lists_the_catalogue_and_the_client_writable_kinds() {
        let entries = schema_entries();
        assert!(entries["payloads"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()));
        let known = entries["known_kinds"].as_array().unwrap();
        assert!(known.iter().any(|k| k == "task.transitioned"));
        assert!(CLIENT_WRITABLE_KINDS
            .iter()
            .all(|k| cog_core::is_known_kind(k)));
    }

    #[test]
    fn subscribe_parses_with_fact_fields_and_without_channels() {
        let msg: crate::websocket_protocol::ClientMessage = serde_json::from_str(
            r#"{"type":"subscribe","kinds":["task.transitioned"],"since":"evt-1","limit":10}"#,
        )
        .expect("a facts subscription does not need channels");
        match msg {
            crate::websocket_protocol::ClientMessage::Subscribe {
                channels,
                kinds,
                since,
                limit,
                ..
            } => {
                assert!(channels.is_empty());
                assert_eq!(kinds, vec!["task.transitioned".to_string()]);
                assert_eq!(since.as_deref(), Some("evt-1"));
                assert_eq!(limit, Some(10));
            }
            other => panic!("parsed as another message: {other:?}"),
        }
    }

    #[test]
    fn snapshot_scope_defaults_to_tasks_and_enforces_the_workspace_boundary() {
        let all = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &all,
            admin: true,
        };
        let member = Caller {
            user_id: "u-a",
            workspaces: &all,
            admin: false,
        };
        assert_eq!(
            snapshot_scope(admin, None, None).unwrap(),
            ("tasks".to_string(), None),
            "an admin sees every workspace"
        );
        assert_eq!(
            snapshot_scope(member, None, None).unwrap().1,
            Some(all.clone()),
            "a member is restricted to its own workspaces"
        );
        let refused = snapshot_scope(member, Some("tasks"), Some("ws-b")).unwrap_err();
        assert_eq!(refused.code, "workspace_forbidden");
        let unknown = snapshot_scope(admin, Some("no_such_projection"), None).unwrap_err();
        assert_eq!(unknown.code, "unknown_projection");
    }

    #[test]
    fn a_snapshot_row_without_a_workspace_is_only_visible_to_an_unrestricted_reader() {
        let restricted = Some(vec!["ws-a".to_string()]);
        assert!(in_workspace_scope(Some("ws-a"), &restricted));
        assert!(!in_workspace_scope(Some("ws-b"), &restricted));
        assert!(!in_workspace_scope(None, &restricted));
        assert!(in_workspace_scope(None, &None));
    }
}
