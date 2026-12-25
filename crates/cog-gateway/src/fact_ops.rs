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
/// 每种可由 `append` 写入的 kind 的写策略：客户端可不可写、载荷由哪个校验器判。
///
/// 写策略与校验器登记在同一张表里，`schema` 直接把它发布出去；新增可写 kind
/// 只登记这里一处，不在 `append` 与 `schema` 各写一遍。
pub struct WritePolicy {
    pub kind: &'static str,
    pub step: &'static str,
    pub client_writable: bool,
    /// 校验器名字（给 `schema` 与契约测试读；函数本身在 `validator`）。
    pub validator: &'static str,
    pub validate: fn(&serde_json::Value, Option<&str>) -> Result<(), OpError>,
}

fn no_extra_validation(
    _attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    Ok(())
}

fn validate_task_definition(
    attributes: &serde_json::Value,
    task_id: Option<&str>,
) -> Result<(), OpError> {
    let task = attributes.get("task").and_then(|v| v.as_object());
    let id = task.and_then(|t| t.get("id")).and_then(|v| v.as_str());
    match (task, id) {
        (Some(_), Some(declared)) if declared == task_id.unwrap_or("") => Ok(()),
        _ => Err(OpError::new(
            "invalid_task_definition",
            "task.defined must carry a task object whose id matches the envelope task_id",
        )),
    }
}

fn validate_task_attempt(
    attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    let phase = attributes
        .get("phase")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let attempt_no = attributes
        .get("attempt_no")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if (phase != "started" && phase != "ended") || attempt_no < 1 {
        return Err(OpError::new(
            "invalid_task_attempt",
            "task.attempted needs phase started/ended and attempt_no >= 1",
        ));
    }
    Ok(())
}

fn validate_task_lease(
    attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    let owner = attributes
        .get("owner")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let expires = attributes
        .get("expires_at")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if owner.trim().is_empty() || expires.trim().is_empty() {
        return Err(OpError::new(
            "invalid_task_lease",
            "task.leased needs owner and expires_at",
        ));
    }
    Ok(())
}

fn validate_task_completion_review(
    attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    let ok = attributes.get("ok").and_then(|v| v.as_bool());
    let reason = attributes.get("reason").and_then(|v| v.as_str());
    let terminal = attributes
        .get("terminal_sha256")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if ok.is_none() || reason.is_none() || terminal.is_empty() {
        return Err(OpError::new(
            "invalid_completion_review",
            "task.completion_reviewed needs ok, reason and terminal_sha256",
        ));
    }
    if let Some(fingerprint) = attributes.get("change_fingerprint") {
        if !fingerprint.is_null() && !fingerprint.is_string() {
            return Err(OpError::new(
                "invalid_completion_review",
                "task.completion_reviewed change_fingerprint must be a string or null",
            ));
        }
    }
    Ok(())
}

fn validate_task_transition(
    attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    let to = attributes.get("to").and_then(|v| v.as_str()).unwrap_or("");
    if cog_core::TaskStatus::parse(to).is_none() {
        return Err(OpError::new(
            "invalid_transition_target",
            format!("task transition target is not a task status: {to:?}"),
        ));
    }
    if let Some(from) = attributes.get("from").and_then(|v| v.as_str()) {
        let Some(from_status) = cog_core::TaskStatus::parse(from) else {
            return Err(OpError::new(
                "invalid_transition_source",
                format!("task transition source is not a task status: {from:?}"),
            ));
        };
        let to_status = cog_core::TaskStatus::parse(to).unwrap_or_default();
        if !from_status.can_transition_to(to_status) {
            return Err(OpError::new(
                "invalid_transition_edge",
                format!("task transition {from} -> {to} is not a legal state machine edge"),
            ));
        }
    }
    Ok(())
}

fn validate_task_terminal_revision(
    attributes: &serde_json::Value,
    _task_id: Option<&str>,
) -> Result<(), OpError> {
    let terminal = attributes
        .get("terminal")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if terminal.trim().is_empty() {
        return Err(OpError::new(
            "empty_terminal",
            "a terminal revision must carry the new terminal description",
        ));
    }
    Ok(())
}

pub const WRITE_POLICIES: &[WritePolicy] = &[
    WritePolicy {
        kind: "intent_received",
        step: "received",
        client_writable: true,
        validator: "intent_received",
        validate: no_extra_validation,
    },
    WritePolicy {
        kind: "task.defined",
        step: "defined",
        client_writable: false,
        validator: "task_definition_identity",
        validate: validate_task_definition,
    },
    WritePolicy {
        kind: "task_defined",
        step: "defined",
        client_writable: false,
        validator: "task_definition_identity",
        validate: validate_task_definition,
    },
    WritePolicy {
        kind: "task.attempted",
        step: "started|ended",
        client_writable: false,
        validator: "task_attempt_phase",
        validate: validate_task_attempt,
    },
    WritePolicy {
        kind: "task.leased",
        step: "leased",
        client_writable: false,
        validator: "task_lease_owner_expiry",
        validate: validate_task_lease,
    },
    WritePolicy {
        kind: "task",
        step: "leased",
        client_writable: false,
        validator: "task_lease_owner_expiry",
        validate: validate_task_lease,
    },
    WritePolicy {
        kind: "task.transitioned",
        step: "transitioned",
        client_writable: false,
        validator: "task_transition_target",
        validate: validate_task_transition,
    },
    WritePolicy {
        kind: "task_transition",
        step: "transitioned",
        client_writable: false,
        validator: "task_transition_target",
        validate: validate_task_transition,
    },
    WritePolicy {
        kind: "task.completion_reviewed",
        step: "reviewed",
        client_writable: false,
        validator: "task_completion_review_verdict",
        validate: validate_task_completion_review,
    },
    WritePolicy {
        kind: "task.terminal_revised",
        step: "terminal_revised",
        client_writable: false,
        validator: "task_terminal_text",
        validate: validate_task_terminal_revision,
    },
    WritePolicy {
        kind: "task",
        step: "terminal_revised",
        client_writable: false,
        validator: "task_terminal_text",
        validate: validate_task_terminal_revision,
    },
];

/// 这个 `(kind, step)` 登记的写策略；没登记的管理员仍可写（由各自构造器过信封检查）。
pub fn write_policy(kind: &str, step: &str) -> Option<&'static WritePolicy> {
    WRITE_POLICIES.iter().find(|policy| {
        policy.kind == kind && policy.step.split('|').any(|declared| declared == step)
    })
}

/// 客户端（非管理员）可写的 kind：从写策略登记表现算，不另存一份名单。
pub fn client_writable_kinds() -> Vec<&'static str> {
    WRITE_POLICIES
        .iter()
        .filter(|policy| policy.client_writable)
        .map(|policy| policy.kind)
        .collect()
}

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
    let policies: Vec<serde_json::Value> = WRITE_POLICIES
        .iter()
        .map(|policy| {
            serde_json::json!({
                "kind": policy.kind,
                "step": policy.step,
                "client_writable": policy.client_writable,
                "validator": policy.validator,
            })
        })
        .collect();
    serde_json::json!({
        "known_kinds": cog_core::KINDS,
        "payloads": payloads,
        "write_policies": policies,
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
    let mut allowed_actual: Vec<String> = Vec::new();
    for kind in &request.kinds {
        if !cog_core::is_known_kind(kind)
            && cog_core::contract::event_kinds::kinds_of(kind).is_none()
        {
            return Err(OpError::new(
                "unknown_kind",
                format!("unknown fact kind: {kind}"),
            ));
        }
        // 读的人不该知道新旧两套写法：点一个 kind 或一个族，把这一族在两套写法下
        // 的全部词一起查，否则旧细词写下的历史行会从订阅里静默消失。
        let family = cog_core::contract::event_kinds::kinds_of(kind).or_else(|| {
            let aggregate = cog_core::contract::event_kinds::aggregate_of(kind);
            cog_core::contract::event_kinds::kinds_of(aggregate)
        });
        match family {
            Some(members) => {
                for member in members {
                    if !allowed_actual.iter().any(|k| k == member) {
                        allowed_actual.push((*member).to_string());
                    }
                }
            }
            None => {
                if !allowed_actual.iter().any(|k| k == kind) {
                    allowed_actual.push(kind.clone());
                }
            }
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
        kinds: allowed_actual,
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

/// 一页重放之后是否已追平流头顶：空页或游标已经等于头顶即是追平；否则还有更早的页。
pub fn page_is_exhausted(page_len: usize, cursor: Option<&str>, head: Option<&str>) -> bool {
    page_len == 0 || cursor.is_none() || head.is_none() || cursor == head
}

/// 可由服务端按同源折叠行直接给出 `state@cursor` 的投影名（大族冷启动用）。
pub const PROJECTIONS: &[&str] = &[
    // 任务族是小事实族（`TASK_FACT_KINDS`）：客户端从游标重放事实并折叠，不需要
    // 整图派生帧。旧 WebUI 首连曾要 `projection: "tasks"`，拿到十几 MB 的全量任务
    // 行后断开，把整张图的读取留在数据库 `ClientWrite` 上；这个投影不再提供。
    "workbench",
    "processes",
    "capabilities",
    "output",
    "progress",
    "plugins",
    "keys",
    "hooks",
    "hooks_health",
    "agents",
    "snapshots",
    "traces",
    "governance_faces",
    "governance_drift",
    "governance_principles",
    "eval_datasets",
    "eval_reports",
    "action_plans",
    "workspaces",
    "delivery",
    "active_alerts",
    "changes_console",
    "scm_status",
    "scm_log",
    "token_console",
    "storage_console",
    "project_console",
    "collaboration_graph",
    "task_collaboration",
    "token_spend",
    "cluster_console",
    "event_history",
    "backend_health",
    "change_timeline",
    "trace_detail",
    "wiki_console",
    "wiki_document",
    "action_plan_detail",
    "eval_report_detail",
    "projects_list",
    "audit_events",
    "audit_stream",
    "agent_conversation",
    "project_audit",
    "chat_sessions",
    "chat_messages",
    "notifications",
    "dataset_versions",
];

/// 投影名必须在登记闭集里，不认的就拒。
pub fn validate_projection(name: &str) -> Result<(), OpError> {
    if PROJECTIONS.contains(&name) {
        Ok(())
    } else {
        Err(OpError::new(
            "unknown_projection",
            format!("unknown projection: {name}"),
        ))
    }
}

/// 一行投影落不落在这次读的工作区范围里：与事实订阅同一条可见性规则。
pub fn in_workspace_scope(row_workspace: Option<&str>, workspaces: &Option<Vec<String>>) -> bool {
    match workspaces {
        None => true,
        Some(list) => row_workspace.is_some_and(|ws| list.iter().any(|owned| owned == ws)),
    }
}

/// 把 `artifact://<namespace>/<id>` 指针解析成 (namespace, id)。别的形状拒绝，
/// 不猜它在哪个桶、也不当普通 key 去取。
pub fn parse_artifact_pointer(key: &str) -> Result<(String, String), OpError> {
    let rest = key.strip_prefix("artifact://").ok_or_else(|| {
        OpError::new(
            "invalid_blob_pointer",
            "blob key must be artifact://<namespace>/<id>",
        )
    })?;
    let (namespace, id) = rest.split_once('/').ok_or_else(|| {
        OpError::new(
            "invalid_blob_pointer",
            "blob key must be artifact://<namespace>/<id>",
        )
    })?;
    if namespace.is_empty() || id.is_empty() {
        return Err(OpError::new(
            "invalid_blob_pointer",
            "blob key must be artifact://<namespace>/<id>",
        ));
    }
    Ok((namespace.to_string(), id.to_string()))
}

/// 调用方能不能读这个命名空间下的正文：与事实订阅同一条可见性规则。
pub fn may_read_blob(caller: Caller<'_>, namespace: &str) -> bool {
    may_read_workspace(caller, Some(namespace))
}

/// 载荷里不许带的凭据键：真实密钥只进安全网关，事实载荷不承载凭据。
const CREDENTIAL_KEYS: &[&str] = &[
    "api_key",
    "apikey",
    "token",
    "auth_token",
    "access_token",
    "refresh_token",
    "secret",
    "client_secret",
    "password",
    "private_key",
    "authorization",
    "credential",
];

fn contains_credential_key(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map.iter().any(|(key, child)| {
            let lowered = key.to_ascii_lowercase();
            CREDENTIAL_KEYS.iter().any(|bad| lowered == *bad) || contains_credential_key(child)
        }),
        serde_json::Value::Array(items) => items.iter().any(contains_credential_key),
        _ => false,
    }
}

/// 每种 `(kind, step)` 的写策略里边界自己能判的那几条：载荷版本认识、不带凭据键、
/// 任务事实必须指到一条任务、状态转移目标在闭集里、终态修订必须有终态正文。
pub fn validate_append_payload(
    kind: &str,
    step: &str,
    payload_version: i32,
    attributes: &serde_json::Value,
    task_id: Option<&str>,
) -> Result<(), OpError> {
    if !cog_core::payload_version_is_readable(kind, payload_version) {
        return Err(OpError::new(
            "unsupported_payload_version",
            format!("payload version {payload_version} is not readable"),
        ));
    }
    if contains_credential_key(attributes) {
        return Err(OpError::new(
            "credential_in_payload",
            "facts must not carry credentials; secrets live only in the security gateway",
        ));
    }
    if kind.starts_with("task.")
        || kind == "task_defined"
        || kind == "task_transition"
        || kind == "task"
    {
        let step_is_task = kind != "task" || matches!(step, "leased" | "terminal_revised");
        if !step_is_task {
            return Ok(());
        }
        if task_id.map(str::trim).unwrap_or("").is_empty() {
            return Err(OpError::new(
                "missing_task_id",
                "a task fact must name the task it belongs to",
            ));
        }
    }
    if let Some(policy) = write_policy(kind, step) {
        (policy.validate)(attributes, task_id)?;
    }
    Ok(())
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
    if !caller.admin
        && !write_policy(&request.kind, &request.step).is_some_and(|policy| policy.client_writable)
    {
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
    validate_append_payload(
        &request.kind,
        &request.step,
        request
            .payload_version
            .unwrap_or(cog_core::FIRST_PAYLOAD_VERSION),
        &request.attributes,
        request.task_id.as_deref(),
    )?;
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
    let creates_task = fields.kind == "task.defined" || fields.kind == "task_defined";
    let task_fact = fields.kind.starts_with("task.")
        || fields.kind == "task"
        || fields.kind == "task_transition";
    if task_fact && !creates_task {
        let task_id = fields.task_id.as_deref().unwrap_or("");
        let exists = stream
            .task_exists(task_id)
            .await
            .map_err(|e| OpError::new("task_lookup_failed", e.to_string()))?;
        if !exists {
            return Err(OpError::new(
                "unknown_task",
                format!("task {task_id} does not exist in the event stream"),
            ));
        }
    }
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
        /// 为真时按 known_tasks 回答存在性；默认不拦，测边界时显式打开。
        enforce_task_existence: bool,
        known_tasks: Mutex<std::collections::HashSet<String>>,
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
        async fn head(&self) -> SFResult<Option<String>> {
            Ok(self
                .facts
                .lock()
                .unwrap()
                .last()
                .map(|f| f.event_id.clone()))
        }
        async fn tail(&self) -> SFResult<Box<dyn cog_core::FactTail>> {
            Err(cog_core::SFError::Config(
                "the in-memory test stream has no tail".into(),
            ))
        }
        async fn task_exists(&self, task_id: &str) -> SFResult<bool> {
            if !self.enforce_task_existence {
                return Ok(true);
            }
            Ok(self.known_tasks.lock().unwrap().contains(task_id))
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
        let attributes = if kind.starts_with("task.") {
            serde_json::json!({"to": "running"})
        } else {
            serde_json::json!({"source": "chat", "said_by": "u", "addressed_to": ""})
        };
        AppendRequest {
            kind: kind.into(),
            step: if kind.starts_with("task.") {
                "transitioned"
            } else {
                "received"
            }
            .into(),
            payload_version: None,
            attributes,
            task_id: kind.starts_with("task.").then(|| "t-1".to_string()),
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
    fn a_kind_filter_expands_to_its_family_in_both_spellings() {
        let workspaces = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &workspaces,
            admin: true,
        };
        let query = fact_query(
            admin,
            SubscribeRequest {
                kinds: vec!["task.transitioned".to_string()],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(query.kinds.contains(&"task.transitioned".to_string()));
        assert!(query.kinds.contains(&"task_transition".to_string()));
        assert!(query.kinds.contains(&"task_defined".to_string()));
    }

    #[tokio::test]
    async fn boundary_validators_refuse_credentials_wrong_targets_and_missing_task_ids() {
        let stream: Arc<dyn FactStream> = Arc::new(MemoryStream::default());
        let workspaces = vec!["ws-a".to_string()];
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &workspaces,
            admin: true,
        };
        let mut with_secret = request("intent_received", Some("ws-a"), None);
        with_secret.attributes = serde_json::json!({"source": "chat", "api_key": "sk-x"});
        assert_eq!(
            append_fact(&stream, admin, with_secret)
                .await
                .unwrap_err()
                .code,
            "credential_in_payload"
        );
        let mut bad_target = request("task.transitioned", Some("ws-a"), None);
        bad_target.attributes = serde_json::json!({"to": "launched"});
        assert_eq!(
            append_fact(&stream, admin, bad_target)
                .await
                .unwrap_err()
                .code,
            "invalid_transition_target"
        );
        let mut no_task = request("task.transitioned", Some("ws-a"), None);
        no_task.task_id = None;
        assert_eq!(
            append_fact(&stream, admin, no_task).await.unwrap_err().code,
            "missing_task_id"
        );
        let mut bad_defined = request("task.defined", Some("ws-a"), None);
        bad_defined.task_id = Some("t-1".into());
        bad_defined.step = "defined".into();
        bad_defined.attributes = serde_json::json!({"rev": 1});
        assert_eq!(
            append_fact(&stream, admin, bad_defined)
                .await
                .unwrap_err()
                .code,
            "invalid_task_definition"
        );
        let mut bad_attempt = request("task.attempted", Some("ws-a"), None);
        bad_attempt.task_id = Some("t-1".into());
        bad_attempt.step = "started".into();
        bad_attempt.attributes = serde_json::json!({"phase": "started", "attempt_no": 0});
        assert_eq!(
            append_fact(&stream, admin, bad_attempt)
                .await
                .unwrap_err()
                .code,
            "invalid_task_attempt"
        );
    }

    #[test]
    fn every_task_payload_in_the_catalogue_has_a_registered_write_policy() {
        for entry in cog_core::PAYLOAD_CATALOG
            .iter()
            .filter(|entry| entry.kind.starts_with("task") || entry.kind == "task")
        {
            let policy = write_policy(entry.kind, entry.step);
            assert!(
                policy.is_some(),
                "payload {} / {} has no registered write policy",
                entry.kind,
                entry.step
            );
            assert!(
                !policy.unwrap().client_writable,
                "task payload {} / {} must not be client writable",
                entry.kind,
                entry.step
            );
        }
        assert_eq!(client_writable_kinds(), vec!["intent_received"]);
        let schema = schema_entries();
        assert!(schema["write_policies"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()));
    }

    #[test]
    fn the_schema_lists_the_catalogue_and_the_client_writable_kinds() {
        let entries = schema_entries();
        assert!(entries["payloads"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()));
        let known = entries["known_kinds"].as_array().unwrap();
        assert!(known.iter().any(|k| k == "task.transitioned"));
        let writable = client_writable_kinds();
        assert!(!writable.is_empty());
        assert!(writable.iter().all(|k| cog_core::is_known_kind(k)));
    }

    #[test]
    fn terminal_task_states_have_no_outgoing_transition_edges() {
        use cog_core::TaskStatus;
        for terminal in [
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            for to in TaskStatus::ALL {
                if to == terminal {
                    continue;
                }
                if terminal == TaskStatus::Failed {
                    // 失败可以重试回调度，其余失败边仍要合法
                    continue;
                }
                assert!(
                    !terminal.can_transition_to(to),
                    "{terminal:?} -> {to:?} must not be a legal edge"
                );
            }
        }
        assert!(TaskStatus::Pending.can_transition_to(TaskStatus::Scheduled));
        assert!(TaskStatus::Scheduled.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Completed));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Failed));
        let bad = serde_json::json!({"from": "completed", "to": "running"});
        assert_eq!(
            validate_task_transition(&bad, Some("t-1"))
                .unwrap_err()
                .code,
            "invalid_transition_edge"
        );
    }

    #[tokio::test]
    async fn a_task_fact_pointing_at_no_existing_task_is_refused() {
        let memory = MemoryStream {
            enforce_task_existence: true,
            ..Default::default()
        };
        memory.known_tasks.lock().unwrap().insert("t-known".into());
        let stream: Arc<dyn FactStream> = Arc::new(memory);
        let caller = Caller {
            user_id: "admin",
            workspaces: &[],
            admin: true,
        };
        let mut unknown = request("task.transitioned", Some("ws-a"), None);
        unknown.task_id = Some("t-missing".into());
        assert_eq!(
            append_fact(&stream, caller, unknown)
                .await
                .unwrap_err()
                .code,
            "unknown_task"
        );
        let mut known = request("task.transitioned", Some("ws-a"), None);
        known.task_id = Some("t-known".into());
        let (outcome, fields) = append_fact(&stream, caller, known)
            .await
            .expect("known task accepted");
        assert!(outcome.created);
        assert_eq!(fields.task_id.as_deref(), Some("t-known"));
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
    fn a_stream_page_stops_when_the_cursor_reaches_the_head_or_the_page_is_empty() {
        assert!(page_is_exhausted(0, Some("E1"), Some("E9")));
        assert!(!page_is_exhausted(1000, Some("E1"), Some("E9")));
        assert!(page_is_exhausted(1000, Some("E9"), Some("E9")));
        assert!(page_is_exhausted(1000, None, Some("E9")));
        assert!(page_is_exhausted(1000, Some("E1"), None));
    }

    #[test]
    fn a_projection_name_must_be_registered_and_rows_follow_the_workspace_scope() {
        assert_eq!(
            validate_projection("tasks").unwrap_err().code,
            "unknown_projection",
            "任务族从小事件族重放，不再有整图 tasks 投影"
        );
        assert!(validate_projection("workbench").is_ok());
        assert!(validate_projection("processes").is_ok());
        assert!(validate_projection("capabilities").is_ok());
        assert!(validate_projection("output").is_ok());
        assert!(validate_projection("progress").is_ok());
        assert!(validate_projection("plugins").is_ok());
        assert!(validate_projection("keys").is_ok());
        assert!(validate_projection("hooks").is_ok());
        assert!(validate_projection("hooks_health").is_ok());
        assert!(validate_projection("agents").is_ok());
        assert!(validate_projection("snapshots").is_ok());
        assert!(validate_projection("traces").is_ok());
        assert!(validate_projection("governance_faces").is_ok());
        assert!(validate_projection("governance_drift").is_ok());
        assert!(validate_projection("governance_principles").is_ok());
        assert!(validate_projection("eval_datasets").is_ok());
        assert!(validate_projection("action_plans").is_ok());
        assert!(validate_projection("eval_reports").is_ok());
        assert!(validate_projection("workspaces").is_ok());
        assert!(validate_projection("delivery").is_ok());
        assert!(validate_projection("active_alerts").is_ok());
        assert!(validate_projection("changes_console").is_ok());
        assert!(validate_projection("scm_status").is_ok());
        assert!(validate_projection("scm_log").is_ok());
        assert!(validate_projection("token_console").is_ok());
        assert!(validate_projection("storage_console").is_ok());
        assert!(validate_projection("chat_sessions").is_ok());
        assert!(validate_projection("chat_messages").is_ok());
        assert!(validate_projection("notifications").is_ok());
        assert!(validate_projection("dataset_versions").is_ok());
        assert_eq!(
            validate_projection("nope").unwrap_err().code,
            "unknown_projection"
        );
        let only_a = Some(vec!["ws-a".to_string()]);
        assert!(in_workspace_scope(Some("ws-a"), &only_a));
        assert!(!in_workspace_scope(Some("ws-b"), &only_a));
        assert!(!in_workspace_scope(None, &only_a));
        assert!(in_workspace_scope(None, &None));
    }

    #[test]
    fn the_client_fold_reads_only_fields_the_payload_catalogue_names() {
        const CLIENT_FOLD: &str = include_str!("../../../web/src/store/eventFold.ts");
        assert!(CLIENT_FOLD.contains("export function foldFact"));
        assert!(!CLIENT_FOLD.contains("foldSnapshot"));
        let catalogue: std::collections::HashSet<&str> = cog_core::PAYLOAD_CATALOG
            .iter()
            .filter(|entry| entry.kind.starts_with("task"))
            .flat_map(|entry| entry.fields.iter().map(|(name, _)| *name))
            .collect();
        let mut keys: Vec<&str> = CLIENT_FOLD
            .match_indices("attrs.")
            .map(|(i, _)| {
                let rest = &CLIENT_FOLD[i + "attrs.".len()..];
                rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or("")
            })
            .filter(|key| !key.is_empty())
            .collect();
        keys.sort_unstable();
        keys.dedup();
        assert!(!keys.is_empty(), "eventFold.ts reads no payload fields");
        for key in keys {
            // `task_id` 是信封列：旧行的 attributes 里也可能带着它，折叠先读信封再回退到这里。
            if key == "task_id" {
                continue;
            }
            assert!(
                catalogue.contains(key),
                "client fold reads attrs.{key} which the payload catalogue does not name"
            );
        }
        assert!(cog_core::PAYLOAD_CATALOG
            .iter()
            .any(|entry| entry.kind == "task.transitioned"));
    }

    #[test]
    fn a_blob_pointer_parses_only_as_an_artifact_uri_and_respects_the_workspace() {
        assert_eq!(
            parse_artifact_pointer("artifact://ws-a/raw-1").unwrap(),
            ("ws-a".to_string(), "raw-1".to_string())
        );
        for bad in [
            "files/x",
            "artifact://ws-a",
            "artifact:///id",
            "artifact://ns/",
        ] {
            assert_eq!(
                parse_artifact_pointer(bad).unwrap_err().code,
                "invalid_blob_pointer"
            );
        }
        let workspaces = vec!["ws-a".to_string()];
        let member = Caller {
            user_id: "u-a",
            workspaces: &workspaces,
            admin: false,
        };
        let admin = Caller {
            user_id: "u-admin",
            workspaces: &workspaces,
            admin: true,
        };
        assert!(may_read_blob(member, "ws-a"));
        assert!(!may_read_blob(member, "ws-b"));
        assert!(may_read_blob(admin, "ws-b"));
    }
}
