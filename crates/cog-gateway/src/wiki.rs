//! Wiki REST API handlers.
//! Provides CRUD endpoints under `/api/v1/wiki/**` backed by a
//! [`cog_core::WikiBackend`] implementation.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

use crate::GatewayState;

/// 审计 3.4：知识库多租户隔离。认证用户的文档落在 `{workspace}/` 前缀下；
/// 未认证请求保持历史全局视图（无前缀），避免存量数据不可见。
fn ns_prefix(claims: Option<&cog_core::Claims>) -> Option<String> {
    claims
        .and_then(|c| c.workspace_ids.first())
        .map(|ws| format!("{ws}/"))
}

fn claims_ref(claims: &Option<axum::Extension<cog_core::Claims>>) -> Option<&cog_core::Claims> {
    claims.as_ref().map(|axum::Extension(c)| c)
}

/// A writeback proposal needs an authenticated principal with write permission.
/// Login/permission rules are the same ones the rest of the platform uses: the
/// `AgentWrite` permission (granted to operator roles, not visitors).
#[allow(clippy::result_large_err)]
fn authorized_writeback_agent<'a>(
    claims: &'a Option<axum::Extension<cog_core::Claims>>,
    doc_path: &str,
) -> Result<&'a str, Response> {
    let Some(c) = claims_ref(claims) else {
        cog_core::contract::event_doc_sync::record_rejection("identity");
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "a writeback proposal needs an authenticated agent"})),
        )
            .into_response());
    };
    if c.sub.trim().is_empty() {
        cog_core::contract::event_doc_sync::record_rejection("identity");
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "a writeback proposal needs an authenticated agent"})),
        )
            .into_response());
    }
    let allowed = c
        .permissions
        .iter()
        .any(|permission| matches!(permission, cog_core::Permission::AgentWrite))
        || c.roles.iter().any(|role| role.is_operator());
    if !allowed {
        cog_core::contract::event_doc_sync::record_rejection("permission");
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error": "this principal has no write permission for documents"})),
        )
            .into_response());
    }
    if !c.doc_write_paths.is_empty()
        && !c
            .doc_write_paths
            .iter()
            .any(|grant| cog_core::contract::observable_surface::selector_matches(grant, doc_path))
    {
        cog_core::contract::event_doc_sync::record_rejection("permission");
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("this principal has no write permission for {doc_path}")
            })),
        )
            .into_response());
    }
    Ok(c.sub.as_str())
}

/// 蒸馏器写出来的页面落在 `pages/` 段下（工作区来源在其前缀之后）。这既是不
/// 再把它读一遍的判据，也是「这一份已经是页面」的唯一标识。
fn is_distilled_page(path: &str) -> bool {
    path.split('/').any(|segment| segment == "pages")
}

/// Paths owned by the document-sync projection: edits must travel through the
/// writeback proposal chain instead of overwriting the projection directly.
fn is_document_projection_path(path: &str) -> bool {
    path.starts_with("design-docs/")
        || path.starts_with("principles/")
        || path.contains("/design-docs/")
        || path.contains("/principles/")
}

/// 同时在读的来源上限：这里界的是活着的轮询，不是接到的请求。
static DISTILL_SLOTS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(8)));

fn prefixed_path(prefix: &Option<String>, path: &str) -> String {
    match prefix {
        Some(p) => format!("{p}{path}"),
        None => path.to_string(),
    }
}

fn strip_ns(prefix: &Option<String>, doc: &mut cog_core::WikiDocument) {
    if let Some(p) = prefix {
        if let Some(stripped) = doc.path.strip_prefix(p.as_str()) {
            doc.path = stripped.to_string();
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateDocumentRequest {
    /// Relative path under the wiki root (e.g. "concepts/auth.md").
    pub path: String,
    /// Markdown content of the document.
    pub content: String,
}

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    /// Required: how many results the caller wants is the caller's decision.
    pub top_k: usize,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// Optional prefix filter (e.g. "concepts/").
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct WikiInfoResponse {
    pub provider: String,
    pub healthy: bool,
}

/// `GET /api/v1/wiki/info` — Provider name + health.
pub async fn info_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "wiki adapter disabled"})),
        )
            .into_response();
    };

    let resp = WikiInfoResponse {
        provider: adapter.provider_name().to_string(),
        healthy: adapter.health_check().await,
    };

    (StatusCode::OK, Json(resp)).into_response()
}

/// `GET /api/v1/wiki` — List all documents (optionally filter by prefix).
pub async fn list_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Query(query): Query<ListQuery>,
) -> Response {
    let prefix = ns_prefix(claims_ref(&claims));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "wiki adapter disabled"})),
        )
            .into_response();
    };

    match adapter.list_documents().await {
        Ok(mut docs) => {
            if let Some(p) = prefix.as_ref() {
                docs.retain(|d| d.path.starts_with(p.as_str()));
                for d in docs.iter_mut() {
                    strip_ns(&prefix, d);
                }
            }
            if let Some(prefix) = query.prefix.as_deref() {
                docs.retain(|d| d.path.starts_with(prefix));
            }
            (StatusCode::OK, Json(json!({"documents": docs}))).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("list failed: {}", e)})),
        )
            .into_response(),
    }
}

/// `POST /api/v1/wiki` — Create or update a wiki document.
pub async fn create_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<CreateDocumentRequest>,
) -> Response {
    let prefix = ns_prefix(claims_ref(&claims));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "wiki adapter disabled"})),
        )
            .into_response();
    };

    if req.path.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "path is required"})),
        )
            .into_response();
    }
    if req.path.contains("..") || req.path.starts_with('/') {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "path must be a relative wiki path"})),
        )
            .into_response();
    }

    let full_path = prefixed_path(&prefix, &req.path);
    if is_document_projection_path(&full_path) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "design-document and principle projections are read-only; submit a writeback proposal carrying base_rev and base_sha256 so the private repository stays the source of truth"
            })),
        )
            .into_response();
    }
    match adapter.ingest_document(&full_path, &req.content).await {
        Ok(()) => {
            // 存下来的只是字节：这页讲什么、该叫什么、留哪几条，是判断，交给名册
            // 上的员工。这里只把活递出去、不等它——一次投递不该把一个 HTTP 请求
            // 挂在模型的墙钟上。蒸馏失败也不回滚这份文档：字节已经存进去了，
            // 回滚会把「没读懂」变成「没收到」。
            let distillation = match state.wiki_distiller.as_ref() {
                // `pages/` 是蒸馏器自己的落点，再把它读一遍就是套娃。
                Some(distiller) if !is_distilled_page(&full_path) => {
                    let distiller = distiller.clone();
                    let source = full_path.clone();
                    let content = req.content.clone();
                    tokio::spawn(async move {
                        // 同时在读的来源有界：一件活最长等它自己的预算那么多秒，
                        // 而投递端点对任何人开放——不设界的话一次批量导入就能让
                        // 进程里堆满每半秒轮询一次的活。排队的那些不轮询，只是
                        // 等一个空位，所以界的是活着的轮询，不是收到的请求。
                        let _slot = DISTILL_SLOTS.clone().acquire_owned().await;
                        match distiller.distill_source(&source, &content).await {
                            Ok(page) => tracing::info!(
                                source = %source,
                                page = %page,
                                "posted source distilled into a wiki page"
                            ),
                            Err(e) => tracing::warn!(
                                source = %source,
                                error = %e,
                                "posted source was stored but not distilled"
                            ),
                        }
                    });
                    "queued"
                }
                _ => "not configured",
            };
            (
                StatusCode::CREATED,
                Json(json!({
                    "path": req.path,
                    "status": "created",
                    "distillation": distillation,
                })),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("create failed: {}", e)})),
        )
            .into_response(),
    }
}

/// `POST /api/v1/wiki/search` — Search for documents.
pub async fn search_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<SearchRequest>,
) -> Response {
    let prefix = ns_prefix(claims_ref(&claims));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "wiki adapter disabled"})),
        )
            .into_response();
    };

    if req.query.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "query must not be empty"})),
        )
            .into_response();
    }

    // 与知识面同一个收口：两条检索路由问的是同一件事（一次 HTTP 请求最多
    // 取回多少行），界因此也只有一份。
    let top_k = crate::knowledge::clamp_top_k(req.top_k);
    match adapter.search(&req.query, top_k).await {
        Ok(mut results) => {
            if let Some(p) = prefix.as_ref() {
                results.retain(|r| r.document.path.starts_with(p.as_str()));
                for r in results.iter_mut() {
                    strip_ns(&prefix, &mut r.document);
                }
            }
            let count = results.len();
            (
                StatusCode::OK,
                Json(json!({"results": results, "count": count})),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("search failed: {}", e)})),
        )
            .into_response(),
    }
}

/// `GET /api/v1/wiki/document` — Read a document by path (query param `path=...`).
/// Using a query parameter avoids issues with slashes and dots in path
/// segments that arise when using path-based routing for arbitrary wiki
/// paths.
#[derive(Debug, Deserialize)]
pub struct GetDocumentQuery {
    pub path: String,
}

pub async fn get_document_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Query(query): Query<GetDocumentQuery>,
) -> Response {
    let prefix = ns_prefix(claims_ref(&claims));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "wiki adapter disabled"})),
        )
            .into_response();
    };

    if query.path.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "path is required"})),
        )
            .into_response();
    }
    if query.path.contains("..") || query.path.starts_with('/') {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "path must be a relative wiki path"})),
        )
            .into_response();
    }

    let full_path = prefixed_path(&prefix, &query.path);
    match adapter.list_documents().await {
        Ok(docs) => {
            if let Some(mut doc) = docs.into_iter().find(|d| d.path == full_path) {
                strip_ns(&prefix, &mut doc);
                (StatusCode::OK, Json(json!(doc))).into_response()
            } else {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error": "document not found", "path": query.path})),
                )
                    .into_response()
            }
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("read failed: {}", e)})),
        )
            .into_response(),
    }
}

/// 知识库读面（同源派生投影 `wiki_console` / `wiki_document` 与 REST 共用同一份读法）。
///
/// 知识库适配器是外置存储，不是本平台事实流；但它仍按固定 op 的投影帧交付，
/// 调用方不各自轮询 REST。工作区前缀与 REST 一样按调用方第一个 workspace 收口。
pub async fn read_wiki_console(
    state: &Arc<GatewayState>,
    workspace: Option<&str>,
) -> serde_json::Value {
    let prefix = workspace.map(|ws| format!("{ws}/"));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return json!({
            "documents": { "data": null, "error": "wiki adapter disabled" },
            "info": { "data": null, "error": "wiki adapter disabled" },
        });
    };
    let documents = match adapter.list_documents().await {
        Ok(mut docs) => {
            if let Some(p) = prefix.as_ref() {
                docs.retain(|d| d.path.starts_with(p.as_str()));
                for d in docs.iter_mut() {
                    strip_ns(&prefix, d);
                }
            }
            json!({ "data": { "documents": docs }, "error": null })
        }
        Err(e) => json!({ "data": null, "error": format!("list failed: {e}") }),
    };
    let info = json!({
        "data": {
            "provider": adapter.provider_name(),
            "healthy": adapter.health_check().await,
        },
        "error": null,
    });
    json!({ "documents": documents, "info": info })
}

pub async fn read_wiki_document(
    state: &Arc<GatewayState>,
    workspace: Option<&str>,
    path: &str,
) -> Result<Option<cog_core::WikiDocument>, String> {
    let prefix = workspace.map(|ws| format!("{ws}/"));
    let Some(adapter) = state.wiki_adapter.as_ref() else {
        return Err("wiki adapter disabled".to_string());
    };
    if path.is_empty() || path.contains("..") || path.starts_with('/') {
        return Err("path must be a relative wiki path".to_string());
    }
    let full_path = prefixed_path(&prefix, path);
    let docs = adapter
        .list_documents()
        .await
        .map_err(|e| format!("read failed: {e}"))?;
    Ok(docs
        .into_iter()
        .find(|d| d.path == full_path)
        .map(|mut doc| {
            strip_ns(&prefix, &mut doc);
            doc
        }))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sync_error_response(error: cog_core::SFError) -> Response {
    let status = match error {
        cog_core::SFError::Validation(_) => StatusCode::BAD_REQUEST,
        cog_core::SFError::Config(_) => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({"error": error.to_string()}))).into_response()
}

async fn mark_task_waiting(
    state: &Arc<GatewayState>,
    task_id: Option<&str>,
    facts: &[cog_core::contract::event_doc_sync::DocSyncFact],
) {
    let (Some(task_id), Some(fact)) = (
        task_id,
        facts
            .iter()
            .find(|fact| fact.action == "writeback_proposed"),
    ) else {
        return;
    };
    let Ok(Some(mut task)) = state.orchestrator.get_task_checked(task_id).await else {
        return;
    };
    if !task.input.is_object() {
        task.input = serde_json::json!({});
    }
    if let Some(obj) = task.input.as_object_mut() {
        obj.insert(
            "wait_reason".into(),
            serde_json::json!("awaiting_design_doc_projection"),
        );
        obj.insert(
            "wait_proposal".into(),
            serde_json::json!({
                "doc_path": fact.doc_path,
                "proposed_sha256": fact.proposed_sha256,
            }),
        );
        obj.insert(
            "wait_started_at".into(),
            serde_json::json!(chrono::Utc::now().to_rfc3339()),
        );
    }
    if let Err(e) = state.orchestrator.replace_task(task).await {
        tracing::warn!(task_id, error = %e, "could not mark task awaiting design-doc projection");
    }
}

/// `POST /api/v1/wiki/doc-sync/project` — project the private repository
/// snapshot into the cluster wiki and record the resulting facts.
pub async fn doc_sync_project_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
) -> Response {
    let Some(service) = state.doc_sync_service.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document sync service is not configured"})),
        )
            .into_response();
    };
    let agent = claims_ref(&claims).map(|c| c.sub.as_str());
    match service.project_snapshot(agent, None).await {
        Ok(facts) => (StatusCode::OK, Json(json!({"facts": facts}))).into_response(),
        Err(error) => sync_error_response(error),
    }
}

/// Read a pending proposal's bytes from the object key carried in
/// `object_ref`, with a fallback for older records that stored the legacy
/// content-addressed key (or a URI containing the key).
async fn read_proposal_object(
    objects: &dyn cog_core::ObjectBackend,
    wb: &cog_core::contract::event_doc_sync::DocWritebackView,
) -> cog_core::SFResult<Option<Vec<u8>>> {
    if let Some(bytes) = objects.get(&wb.object_ref).await? {
        return Ok(Some(bytes));
    }
    let legacy = if wb.doc_path.starts_with("principles/") {
        wb.object_ref
            .find("doc-sync/sealed/")
            .map(|at| wb.object_ref[at..].to_string())
    } else {
        Some(format!("doc-sync/{}", wb.proposed_sha256))
    };
    match legacy {
        Some(key) if key != wb.object_ref => objects.get(&key).await,
        _ => Ok(None),
    }
}

/// Retry one pending proposal through the path its document root requires:
/// principles must pass sealed-bundle verification, design documents take the
/// plain writeback path.
async fn retry_pending_writeback(
    service: &dyn cog_core::contract::event_doc_sync::DocSyncService,
    objects: &dyn cog_core::ObjectBackend,
    wb: &cog_core::contract::event_doc_sync::DocWritebackView,
) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
    let Some(bytes) = read_proposal_object(objects, wb).await? else {
        return Err(cog_core::SFError::Validation(format!(
            "pending writeback object is missing: {}",
            wb.object_ref
        )));
    };
    if wb.doc_path.starts_with("principles/") {
        service
            .submit_principle_writeback(
                &wb.doc_path,
                &bytes,
                &wb.base_rev,
                &wb.base_sha256,
                &wb.object_ref,
                Some(wb.author.as_str()),
                None,
            )
            .await
    } else {
        let content = String::from_utf8(bytes).map_err(|e| {
            cog_core::SFError::Validation(format!("pending writeback bytes are not UTF-8: {e}"))
        })?;
        service
            .submit_design_writeback(
                &wb.doc_path,
                &content,
                &wb.base_rev,
                &wb.base_sha256,
                &wb.object_ref,
                Some(wb.author.as_str()),
                None,
            )
            .await
    }
}

/// `POST /api/v1/wiki/doc-sync/retry-writebacks` — retry pending proposals
/// whose bytes are already in the content-addressed object store.
pub async fn doc_sync_retry_writebacks_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let Some(service) = state.doc_sync_service.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document sync service is not configured"})),
        )
            .into_response();
    };
    let Some(reader) = state.design_doc_status.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document status reader is not configured"})),
        )
            .into_response();
    };
    let Some(objects) = state.object_backend.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "object storage is not configured for writeback proposals"})),
        )
            .into_response();
    };
    let pending = match reader.pending_writebacks().await {
        Ok(pending) => pending,
        Err(error) => return sync_error_response(error),
    };
    let mut retried = Vec::new();
    let mut errors = Vec::new();
    for wb in pending {
        match retry_pending_writeback(service.as_ref(), objects.as_ref(), &wb).await {
            Ok(facts) => retried.push(json!({"doc_path": wb.doc_path, "facts": facts})),
            Err(error) => errors.push(json!({"doc_path": wb.doc_path, "error": error.to_string()})),
        }
    }
    (
        StatusCode::OK,
        Json(json!({"retried": retried, "errors": errors})),
    )
        .into_response()
}

/// `POST /api/v1/wiki/doc-sync/rebuild` — re-read the doc-sync state from the
/// append-only event stream and report its shape.
pub async fn doc_sync_rebuild_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let Some(reader) = state.design_doc_status.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document status reader is not configured"})),
        )
            .into_response();
    };
    match reader.rebuild_projections().await {
        Ok(report) => (StatusCode::OK, Json(json!({"rebuild": report}))).into_response(),
        Err(error) => sync_error_response(error),
    }
}

/// `GET /api/v1/wiki/doc-sync/revisions` — projected revision history of all
/// design documents (old revs stay queryable for audit).
pub async fn doc_sync_revisions_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let Some(reader) = state.design_doc_status.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document status reader is not configured"})),
        )
            .into_response();
    };
    match reader.design_doc_revisions().await {
        Ok(revisions) => (StatusCode::OK, Json(json!({"revisions": revisions}))).into_response(),
        Err(error) => sync_error_response(error),
    }
}

#[derive(Debug, Deserialize)]
pub struct DocWritebackRequest {
    pub doc_path: String,
    pub content: String,
    pub base_rev: String,
    pub base_sha256: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

/// `POST /api/v1/wiki/doc-sync/writeback` — accept a wiki edit only through
/// the writeback proposal chain; the private repository stays the source of
/// truth and a stale baseline becomes a conflict fact.
pub async fn doc_sync_writeback_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<DocWritebackRequest>,
) -> Response {
    if req.doc_path.starts_with("principles/") {
        cog_core::contract::event_doc_sync::record_rejection("path");
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "principle documents only accept sealed-bundle proposals through /api/v1/wiki/doc-sync/principle-writeback"
            })),
        )
            .into_response();
    }
    let agent = match authorized_writeback_agent(&claims, &req.doc_path) {
        Ok(agent) => agent,
        Err(response) => return response,
    };
    if req.content.trim().is_empty() {
        cog_core::contract::event_doc_sync::record_rejection("blank");
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "a design writeback proposal needs non-blank content"})),
        )
            .into_response();
    }
    let Some(service) = state.doc_sync_service.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document sync service is not configured"})),
        )
            .into_response();
    };
    let Some(objects) = state.object_backend.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "object storage is not configured for writeback proposals"})),
        )
            .into_response();
    };
    let digest = sha256_hex(req.content.as_bytes());
    let object_ref = format!("doc-sync/{digest}");
    if let Err(error) = objects.put(&object_ref, req.content.as_bytes()).await {
        return sync_error_response(error);
    }
    match service
        .submit_design_writeback(
            &req.doc_path,
            &req.content,
            &req.base_rev,
            &req.base_sha256,
            &object_ref,
            Some(agent),
            req.task_id.as_deref(),
        )
        .await
    {
        Ok(facts) => {
            mark_task_waiting(&state, req.task_id.as_deref(), &facts).await;
            (StatusCode::OK, Json(json!({"facts": facts}))).into_response()
        }
        Err(error) => sync_error_response(error),
    }
}

#[derive(Debug, Deserialize)]
pub struct PrincipleWritebackRequest {
    pub doc_path: String,
    pub sealed_envelope_b64: String,
    pub base_rev: String,
    pub base_sha256: String,
    #[serde(default)]
    pub task_id: Option<String>,
}

/// `POST /api/v1/wiki/doc-sync/principle-writeback` — principle edits are
/// accepted only as sealed bundles; an invalid signature leaves a proposal
/// and conflict fact and never overwrites the private repository.
pub async fn doc_sync_principle_writeback_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<PrincipleWritebackRequest>,
) -> Response {
    let agent = match authorized_writeback_agent(&claims, &req.doc_path) {
        Ok(agent) => agent,
        Err(response) => return response,
    };
    let Some(service) = state.doc_sync_service.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "design-document sync service is not configured"})),
        )
            .into_response();
    };
    let Some(objects) = state.object_backend.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "object storage is not configured for writeback proposals"})),
        )
            .into_response();
    };
    use base64::Engine as _;
    let sealed = match base64::engine::general_purpose::STANDARD.decode(&req.sealed_envelope_b64) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": format!("sealed_envelope_b64 is not base64: {error}")})),
            )
                .into_response();
        }
    };
    let digest = sha256_hex(&sealed);
    let object_ref = format!("doc-sync/sealed/{digest}");
    if let Err(error) = objects.put(&object_ref, &sealed).await {
        return sync_error_response(error);
    }
    match service
        .submit_principle_writeback(
            &req.doc_path,
            &sealed,
            &req.base_rev,
            &req.base_sha256,
            &object_ref,
            Some(agent),
            req.task_id.as_deref(),
        )
        .await
    {
        Ok(facts) => {
            mark_task_waiting(&state, req.task_id.as_deref(), &facts).await;
            (StatusCode::OK, Json(json!({"facts": facts}))).into_response()
        }
        Err(error) => sync_error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::claims;
    use cog_core::ObjectBackend;

    fn doc(path: &str) -> cog_core::WikiDocument {
        cog_core::WikiDocument {
            path: path.into(),
            title: "t".into(),
            content: "c".into(),
            tags: None,
            created_at: None,
            updated_at: None,
        }
    }

    /// 页面在任何命名空间下都认得出：工作区的页面在 `{workspace}/pages/`，全局
    /// 的在 `pages/`。只认前一种会让工作区的页面被再读一遍。
    #[test]
    fn a_distilled_page_is_recognised_in_any_namespace() {
        assert!(is_distilled_page("pages/auth-1a2b3c4d.md"));
        assert!(is_distilled_page("ws-alpha/pages/auth-1a2b3c4d.md"));
        assert!(!is_distilled_page("notes/auth.md"));
        assert!(!is_distilled_page("ws-alpha/notes/pages-of-history.md"));
    }

    #[test]
    fn unauthenticated_has_no_prefix() {
        assert_eq!(ns_prefix(None), None);
        let c = claims(&[]);
        assert_eq!(ns_prefix(Some(&c)), None);
    }

    #[test]
    fn authenticated_gets_workspace_prefix() {
        let c = claims(&["ws-alpha"]);
        assert_eq!(ns_prefix(Some(&c)), Some("ws-alpha/".to_string()));
    }

    struct RecordingSync {
        calls: std::sync::Mutex<Vec<(String, Vec<u8>, String)>>,
    }

    #[async_trait::async_trait]
    impl cog_core::contract::event_doc_sync::DocSyncService for RecordingSync {
        async fn project_snapshot(
            &self,
            _agent_id: Option<&str>,
            _task_id: Option<&str>,
        ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
            Ok(Vec::new())
        }

        async fn submit_design_writeback(
            &self,
            doc_path: &str,
            content: &str,
            _base_rev: &str,
            _base_sha256: &str,
            object_ref: &str,
            _agent_id: Option<&str>,
            _task_id: Option<&str>,
        ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
            self.calls.lock().unwrap().push((
                format!("design:{doc_path}"),
                content.as_bytes().to_vec(),
                object_ref.to_string(),
            ));
            Ok(Vec::new())
        }

        async fn submit_principle_writeback(
            &self,
            doc_path: &str,
            sealed_envelope: &[u8],
            _base_rev: &str,
            _base_sha256: &str,
            object_ref: &str,
            _agent_id: Option<&str>,
            _task_id: Option<&str>,
        ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
            self.calls.lock().unwrap().push((
                format!("principle:{doc_path}"),
                sealed_envelope.to_vec(),
                object_ref.to_string(),
            ));
            Ok(Vec::new())
        }
    }

    fn pending(
        doc_path: &str,
        proposed_sha256: &str,
        object_ref: &str,
    ) -> cog_core::contract::event_doc_sync::DocWritebackView {
        cog_core::contract::event_doc_sync::DocWritebackView {
            doc_path: doc_path.into(),
            base_rev: "rev1".into(),
            base_sha256: "a".repeat(64),
            proposed_sha256: proposed_sha256.into(),
            object_ref: object_ref.into(),
            author: "editor".into(),
            at: "2026-12-18T00:00:00Z".into(),
            task_id: None,
        }
    }

    #[tokio::test]
    async fn retry_sends_principles_through_the_sealed_path() {
        let objects = cog_test_support::MemoryObjectBackend::new();
        let sealed_key = "doc-sync/sealed/sealedhash";
        objects.put(sealed_key, b"sealed-bytes").await.unwrap();
        let service = RecordingSync {
            calls: std::sync::Mutex::new(Vec::new()),
        };
        retry_pending_writeback(
            &service,
            &objects,
            &pending("principles/no-hardcoding.md", "contenthash", sealed_key),
        )
        .await
        .unwrap();
        let calls = service.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "principle:principles/no-hardcoding.md");
        assert_eq!(calls[0].1, b"sealed-bytes");
    }

    #[tokio::test]
    async fn retry_sends_design_documents_through_the_plain_path() {
        let objects = cog_test_support::MemoryObjectBackend::new();
        let key = "doc-sync/contenthash";
        objects.put(key, b"design body").await.unwrap();
        let service = RecordingSync {
            calls: std::sync::Mutex::new(Vec::new()),
        };
        retry_pending_writeback(
            &service,
            &objects,
            &pending("specs/design.md", "contenthash", key),
        )
        .await
        .unwrap();
        let calls = service.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "design:specs/design.md");
        assert_eq!(calls[0].1, b"design body");
    }

    #[test]
    fn strip_ns_removes_only_matching_prefix() {
        let prefix = Some("ws-alpha/".to_string());
        let mut d = doc("ws-alpha/concepts/auth.md");
        strip_ns(&prefix, &mut d);
        assert_eq!(d.path, "concepts/auth.md");

        let mut foreign = doc("ws-beta/concepts/auth.md");
        strip_ns(&prefix, &mut foreign);
        assert_eq!(foreign.path, "ws-beta/concepts/auth.md");

        let mut legacy = doc("concepts/auth.md");
        strip_ns(&None, &mut legacy);
        assert_eq!(legacy.path, "concepts/auth.md");
    }

    #[tokio::test]
    async fn a_writeback_needs_an_authenticated_principal_with_write_permission() {
        let none: Option<axum::Extension<cog_core::Claims>> = None;
        assert_eq!(
            authorized_writeback_agent(&none, "specs/design.md")
                .unwrap_err()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let mut visitor = claims(&[]);
        visitor.roles = vec![cog_core::Role::Visitor];
        visitor.permissions = vec![cog_core::Permission::AgentRead];
        let visitor = Some(axum::Extension(visitor));
        assert_eq!(
            authorized_writeback_agent(&visitor, "specs/design.md")
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut writer = claims(&[]);
        writer.permissions = vec![cog_core::Permission::AgentWrite];
        let writer = Some(axum::Extension(writer));
        assert_eq!(
            authorized_writeback_agent(&writer, "specs/design.md").unwrap(),
            "u1"
        );
        let mut scoped = claims(&[]);
        scoped.permissions = vec![cog_core::Permission::AgentWrite];
        scoped.doc_write_paths = vec!["specs/**".into()];
        let scoped = Some(axum::Extension(scoped));
        assert_eq!(
            authorized_writeback_agent(&scoped, "specs/design.md").unwrap(),
            "u1"
        );
        assert_eq!(
            authorized_writeback_agent(&scoped, "internal-docs/design.md")
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
}
