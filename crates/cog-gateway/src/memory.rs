use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::GatewayState;
use cog_core::MetricSample;
use cog_core::RawSource;

const DEFAULT_NS: &str = cog_core::DEFAULT_MEMORY_NAMESPACE;

/// 审计 3.4：从 JWT Claims 派生有效命名空间（多租户记忆隔离）。
/// 取第一个 workspace 作为命名空间；未认证或无 workspace 时回退 default，
/// 保证历史行为不回退。
fn effective_ns(claims: Option<&cog_core::Claims>) -> String {
    claims
        .and_then(|c| c.workspace_ids.first().cloned())
        .unwrap_or_else(|| DEFAULT_NS.to_string())
}

fn claims_ref(claims: &Option<axum::Extension<cog_core::Claims>>) -> Option<&cog_core::Claims> {
    claims.as_ref().map(|axum::Extension(c)| c)
}

#[derive(Debug, Deserialize)]
pub struct IngestRequest {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub content_type: String,
    /// 这批字节要拿来干什么，缺省 `learn`（历史调用的行为）。
    /// 归档与学习对同一段正文要的处理是相反的，所以目的必须随请求来。
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Serialize)]
pub struct IngestResponse {
    pub raw_uri: String,
    pub schema_count: usize,
    /// 归档请求没有摘要：`null` 是「没要」，不是「要了没拿到」。
    pub summary_id: Option<String>,
    /// 网关实际执行的是哪一种目的。调用方按它解释上面的两个字段。
    pub purpose: String,
}

#[derive(Debug, Deserialize)]
pub struct BatchIngestItem {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Deserialize)]
pub struct BatchIngestRequest {
    pub items: Vec<BatchIngestItem>,
}

#[derive(Debug, Serialize)]
pub struct BatchIngestResult {
    pub id: String,
    pub raw_uri: String,
    pub schema_count: usize,
    pub summary_id: Option<String>,
    pub purpose: String,
}

/// 写入面接受的两件事，别无第三件。
///
/// 归档写进来的正文是**产物**（工具输出的尾巴、抓下来的页面），学习写进来的
/// 才是**材料**。此前两者走同一条路：入口不看 `content_type`、无条件问抽取器，
/// 于是一次归档回来的是一段 200 字前缀被当成摘要存了下来——预览被读成结论。
/// 目的因此成为请求的一部分，缺省 `learn` 保住历史调用，认不出的目的直接拒，
/// 不许悄悄落回 `learn` 再截一段出去。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IngestPurpose {
    Archive,
    Learn,
}

impl IngestPurpose {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "" | "learn" => Ok(Self::Learn),
            "archive" => Ok(Self::Archive),
            other => Err(format!(
                "unknown purpose {other:?}: expected \"archive\" or \"learn\""
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Learn => "learn",
        }
    }
}

/// 学习面的拒收判据：一条载荷**没抽出任何结构**，而它的摘要又正好是载荷被
/// 截断的真前缀，那这条摘要就是「前 200 字」在冒充结论——归档载荷当初就是
/// 这样落地的，换个 `purpose` 并不能把它变成学习材料。
///
/// 判「是不是预览」用**形状**而不是字数：摘要恰是被发送正文的真前缀，说明它
/// 是从载荷里切下来的；LLM 抽取器给的摘要是改写，不会命中原字节。所以这条
/// 判据不会误伤真的摘要，也不在网关里重抄抽取器的窗口长度。
fn truncated_learning_payload(
    schema_len: usize,
    summary_text: &str,
    payload_text: &str,
) -> Option<String> {
    if schema_len > 0 {
        return None;
    }
    let is_cut = payload_text.len() > summary_text.len() && payload_text.starts_with(summary_text);
    if !is_cut {
        return None;
    }
    Some(format!(
        "nothing was extracted from this payload and its summary would be the first {} characters: \
         send it with purpose \"archive\", or include @entity:/@relation:/@event: lines",
        summary_text.chars().count()
    ))
}

#[derive(Debug, Serialize)]
pub struct BatchIngestResponse {
    pub processed: usize,
    pub results: Vec<BatchIngestResult>,
    pub errors: Vec<BatchIngestError>,
}

#[derive(Debug, Serialize)]
pub struct BatchIngestError {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Deserialize)]
pub struct SchemaSearchQuery {
    pub query: String,
    /// Required: how many rows the caller wants is the caller's decision.
    pub limit: usize,
}

#[derive(Debug, Serialize)]
pub struct SchemaSearchResponse {
    pub results: Vec<SchemaResult>,
}

#[derive(Debug, Serialize)]
pub struct SchemaResult {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub key: String,
    pub confidence: f32,
}

#[derive(Debug, Deserialize)]
pub struct SummarySearchRequest {
    pub embedding: Vec<f32>,
    /// Required: how many neighbours the caller wants is the caller's decision.
    pub top_k: usize,
}

#[derive(Debug, Serialize)]
pub struct SummarySearchResponse {
    pub results: Vec<SummaryResult>,
}

#[derive(Debug, Deserialize)]
pub struct UnifiedSearchRequest {
    pub query: String,
    #[serde(default)]
    pub embedding: Vec<f32>,
    /// Required: how many neighbours the caller wants is the caller's decision.
    pub top_k: usize,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "lowercase")]
pub enum UnifiedResult {
    Schema(SchemaResult),
    Summary(SummaryResult),
}

#[derive(Debug, Serialize)]
pub struct UnifiedSearchResponse {
    pub results: Vec<UnifiedResult>,
}

#[derive(Debug, Serialize)]
pub struct SchemaListResponse {
    pub results: Vec<SchemaResult>,
}

#[derive(Debug, Serialize)]
pub struct SummaryListResponse {
    pub results: Vec<SummaryResult>,
}

#[derive(Debug, Serialize)]
pub struct SummaryResult {
    pub id: String,
    pub text: String,
    pub score: f32,
    pub confidence: f32,
}

pub async fn ingest_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<IngestRequest>,
) -> Response {
    if let Some(reason) = cog_core::raw_id_key_error(&req.id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("invalid raw id {:?}: {reason}", req.id)})),
        )
            .into_response();
    }

    let purpose = match IngestPurpose::parse(&req.purpose) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    };

    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b.clone(),
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    // 归档只要原文：抽取器装没装与它无关，所以这一支不问、也不因它缺而失败。
    let ingestor = match purpose {
        IngestPurpose::Archive => None,
        IngestPurpose::Learn => match state.memory_ingestor.as_ref() {
            Some(i) => Some(i.clone()),
            None => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"error": "memory ingestor disabled"})),
                )
                    .into_response();
            }
        },
    };

    let content_type = if req.content_type.is_empty() {
        "text/plain"
    } else {
        &req.content_type
    };

    let raw = RawSource::new(&req.id, &ns, content_type, req.text.into_bytes());

    let Some(ingestor) = ingestor else {
        let raw_uri = match backend.archive_raw(&raw).await {
            Ok(uri) => uri,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": format!("archive failed: {}", e)})),
                )
                    .into_response();
            }
        };
        return (
            StatusCode::OK,
            Json(IngestResponse {
                raw_uri,
                schema_count: 0,
                summary_id: None,
                purpose: purpose.as_str().to_string(),
            }),
        )
            .into_response();
    };

    let (schema, summary) = match ingestor.ingest(&raw).await {
        Ok(entries) => entries,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("ingestion failed: {}", e)})),
            )
                .into_response();
        }
    };

    // 拒收排在归档之前：调用方拿到 400 之后不会重试成归档，raw 层也不该留下
    // 这一份半成品。
    if let Some(reason) = truncated_learning_payload(
        schema.len(),
        &summary.text,
        &String::from_utf8_lossy(&raw.payload),
    ) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
    }

    let raw_uri = match backend.archive_raw(&raw).await {
        Ok(uri) => uri,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("archive failed: {}", e)})),
            )
                .into_response();
        }
    };

    // 派生条目是这次学习请求的产物：写不进存储就等于没交付。原文已经归档
    // （上面那一步真做成了），所以答复要说清做到了哪一步——不能拿 200 把两件事
    // 一起盖过去，也不能报一个读的人照着查不到条数的 `schema_count`。
    let mut stored = 0;
    let mut first_error: Option<cog_core::SFError> = None;
    for entry in &schema {
        match backend.store_schema(&ns, entry).await {
            Ok(()) => stored += 1,
            Err(e) => {
                tracing::warn!("Schema store failed: {}", e);
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }
    if let Some(e) = first_error {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": format!(
                    "原文已归档到 {raw_uri}，但 schema 条目只写进 {stored}/{} 条：{e}",
                    schema.len()
                ),
            })),
        )
            .into_response();
    }

    if let Err(e) = backend.store_summary(&ns, &summary).await {
        tracing::warn!("Summary store failed: {}", e);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": format!(
                    "原文已归档到 {raw_uri}，schema 已写入 {} 条，但摘要没有写进存储：{e}",
                    schema.len()
                ),
            })),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(IngestResponse {
            raw_uri,
            schema_count: schema.len(),
            summary_id: Some(summary.id),
            purpose: purpose.as_str().to_string(),
        }),
    )
        .into_response()
}

pub async fn batch_ingest_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<BatchIngestRequest>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b.clone(),
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    // 一批里可以混着两种目的，所以抽取器只在真有 learn 条目时才需要：
    // 缺抽取器不再是整批 503，而是每条 learn 各自报错，归档条目照存。
    let ingestor = state.memory_ingestor.as_ref().cloned();

    let mut results = Vec::new();
    let mut errors = Vec::new();

    for item in req.items {
        if let Some(reason) = cog_core::raw_id_key_error(&item.id) {
            errors.push(BatchIngestError {
                id: item.id,
                error: format!("invalid raw id: {reason}"),
            });
            continue;
        }

        let purpose = match IngestPurpose::parse(&item.purpose) {
            Ok(p) => p,
            Err(e) => {
                errors.push(BatchIngestError {
                    id: item.id,
                    error: e,
                });
                continue;
            }
        };

        let content_type = if item.content_type.is_empty() {
            "text/plain"
        } else {
            &item.content_type
        };

        let raw = RawSource::new(&item.id, &ns, content_type, item.text.into_bytes());

        let ingested = match purpose {
            IngestPurpose::Archive => None,
            IngestPurpose::Learn => match ingestor.as_ref() {
                Some(i) => match i.ingest(&raw).await {
                    Ok(entries) => Some(entries),
                    Err(e) => {
                        errors.push(BatchIngestError {
                            id: item.id,
                            error: format!("ingestion failed: {}", e),
                        });
                        continue;
                    }
                },
                None => {
                    errors.push(BatchIngestError {
                        id: item.id,
                        error: "memory ingestor disabled".to_string(),
                    });
                    continue;
                }
            },
        };

        // 与单条入口同一条判据；拒收排在归档之前，raw 层不留半成品。
        if let Some((schema, summary)) = ingested.as_ref() {
            if let Some(reason) = truncated_learning_payload(
                schema.len(),
                &summary.text,
                &String::from_utf8_lossy(&raw.payload),
            ) {
                errors.push(BatchIngestError {
                    id: item.id,
                    error: reason,
                });
                continue;
            }
        }

        let raw_uri = match backend.archive_raw(&raw).await {
            Ok(uri) => uri,
            Err(e) => {
                errors.push(BatchIngestError {
                    id: item.id,
                    error: format!("archive failed: {}", e),
                });
                continue;
            }
        };

        let (schema_count, summary_id) = match ingested {
            Some((schema, summary)) => {
                let mut stored = 0;
                let mut first_error: Option<cog_core::SFError> = None;
                for entry in &schema {
                    match backend.store_schema(&ns, entry).await {
                        Ok(()) => stored += 1,
                        Err(e) => {
                            tracing::warn!("Schema store failed: {}", e);
                            if first_error.is_none() {
                                first_error = Some(e);
                            }
                        }
                    }
                }
                // 与单条入口同一条判据：原文归档了，派生条目没写进去，这条就
                // 不算处理完——它要出现在 `errors` 里，而不是带着一份查不到的
                // 条数混进 `results`。
                let store_error = match first_error {
                    Some(e) => Some(format!(
                        "原文已归档到 {raw_uri}，但 schema 条目只写进 {stored}/{} 条：{e}",
                        schema.len()
                    )),
                    None => match backend.store_summary(&ns, &summary).await {
                        Ok(()) => None,
                        Err(e) => {
                            tracing::warn!("Summary store failed: {}", e);
                            Some(format!(
                                "原文已归档到 {raw_uri}，schema 已写入 {stored} 条，但摘要没有写进存储：{e}"
                            ))
                        }
                    },
                };
                if let Some(error) = store_error {
                    errors.push(BatchIngestError { id: item.id, error });
                    continue;
                }

                (schema.len(), Some(summary.id))
            }
            None => (0, None),
        };

        results.push(BatchIngestResult {
            id: item.id,
            raw_uri,
            schema_count,
            summary_id,
            purpose: purpose.as_str().to_string(),
        });
    }

    (
        StatusCode::OK,
        Json(BatchIngestResponse {
            processed: results.len(),
            results,
            errors,
        }),
    )
        .into_response()
}

pub async fn schema_search_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Query(params): Query<SchemaSearchQuery>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend
        .search_schema(&ns, &params.query, params.limit)
        .await
    {
        Ok(results) => {
            let items: Vec<SchemaResult> = results
                .into_iter()
                .map(|r| SchemaResult {
                    id: r.entry.id,
                    kind: r.entry.kind.as_str().to_string(),
                    name: r.entry.name,
                    key: r.entry.key,
                    confidence: r.entry.confidence,
                })
                .collect();
            (
                StatusCode::OK,
                Json(SchemaSearchResponse { results: items }),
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

pub async fn summary_search_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<SummarySearchRequest>,
) -> Response {
    // This endpoint ranks by vector similarity and has no text query to fall
    // back to, so an empty embedding leaves it nothing to rank with. Accepting
    // it would return the collection's first points at score 0.0, which reads
    // like a result set that lost the query rather than like a caller error.
    if req.embedding.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "embedding must not be empty: this endpoint ranks by vector similarity; \
                          use /api/v1/memory/search for text queries"
            })),
        )
            .into_response();
    }

    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend
        .search_summary(&ns, &req.embedding, req.top_k, None)
        .await
    {
        Ok(results) => {
            let items: Vec<SummaryResult> = results
                .into_iter()
                .map(|r| SummaryResult {
                    id: r.entry.id,
                    text: r.entry.text,
                    score: r.score,
                    confidence: r.entry.confidence,
                })
                .collect();
            (
                StatusCode::OK,
                Json(SummarySearchResponse { results: items }),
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

/// The listing cap applied when a caller does not set `limit`.
///
/// A listing carries each item's metadata, which the object store can only
/// supply by reading that item's envelope, so the number of store round trips
/// grows with the number of items returned. An uncapped request would therefore
/// turn "list the namespace" into one read per id; the cap keeps a listing to a
/// bounded number of reads and reports the untrimmed `total` so the caller can
/// see it was a prefix.
// cap: fixed — 列原始记忆时没传 limit 的兜底条数；调用方能要更多，这是默认不是上限
// keep: 删掉后不传 limit 的调用方没有兜底页长，整段原始记忆搬进响应；由「这是默认不是上限」兜住
const DEFAULT_RAW_LIST_LIMIT: usize = 100;

#[derive(Debug, Deserialize)]
pub struct ListRawQuery {
    pub prefix: Option<String>,
    /// An upper bound on how many ids come back. A listing over a busy namespace
    /// can outgrow a caller's context window, so the cap is applied here rather
    /// than left to the caller to trim after paying for the whole list.
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct ListRawResponse {
    /// Each source's id and shape, bytes excluded: a caller choosing what to
    /// read next needs the size and type, and a listing of bare ids would make
    /// that choice cost one read per candidate.
    pub items: Vec<cog_core::RawMetadata>,
    /// The number of sources the store held before `limit` was applied. Equal to
    /// `items.len()` when nothing was dropped; larger means the caller saw a
    /// prefix of a bigger list and must not read it as the whole of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
}

/// Render a raw payload for a JSON body.
///
/// Text passes through as UTF-8, anything else as base64, with the encoding
/// named alongside so the caller never has to guess which form arrived. One
/// field, not both: the payload can be large, and shipping it twice would double
/// the cost of every read for a caller that can decode one of them.
fn encode_raw_payload_inline(payload: &[u8]) -> (&'static str, String) {
    match std::str::from_utf8(payload) {
        Ok(text) => ("utf8", text.to_string()),
        Err(_) => (
            "base64",
            base64::engine::general_purpose::STANDARD.encode(payload),
        ),
    }
}

pub async fn unified_search_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(req): Json<UnifiedSearchRequest>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    let embedding = if req.embedding.is_empty() {
        None
    } else {
        Some(req.embedding.as_slice())
    };

    match backend
        .search_all(&ns, &req.query, embedding, req.top_k, None)
        .await
    {
        Ok(results) => {
            let items: Vec<UnifiedResult> = results
                .into_iter()
                .map(|r| match r {
                    cog_core::UnifiedSearchResult::Schema(s) => {
                        UnifiedResult::Schema(SchemaResult {
                            id: s.entry.id,
                            kind: s.entry.kind.as_str().to_string(),
                            name: s.entry.name,
                            key: s.entry.key,
                            confidence: s.entry.confidence,
                        })
                    }
                    cog_core::UnifiedSearchResult::Summary(s) => {
                        UnifiedResult::Summary(SummaryResult {
                            id: s.entry.id,
                            text: s.entry.text,
                            score: s.score,
                            confidence: s.entry.confidence,
                        })
                    }
                })
                .collect();
            (
                StatusCode::OK,
                Json(UnifiedSearchResponse { results: items }),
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

pub async fn list_schema_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.list_schema(&ns).await {
        Ok(entries) => {
            let items: Vec<SchemaResult> = entries
                .into_iter()
                .map(|e| SchemaResult {
                    id: e.id,
                    kind: e.kind.as_str().to_string(),
                    name: e.name,
                    key: e.key,
                    confidence: e.confidence,
                })
                .collect();
            (StatusCode::OK, Json(SchemaListResponse { results: items })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("list failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn list_summary_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.list_summary(&ns).await {
        Ok(entries) => {
            let items: Vec<SummaryResult> = entries
                .into_iter()
                .map(|e| SummaryResult {
                    id: e.id,
                    text: e.text,
                    score: 0.0,
                    confidence: e.confidence,
                })
                .collect();
            (StatusCode::OK, Json(SummaryListResponse { results: items })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("list failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn list_raw_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Query(params): Query<ListRawQuery>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    let prefix = params.prefix.as_deref();
    // An absent `limit` still has to bound the work: the enrichment reads one
    // stored envelope per returned item, so "no cap" would mean one store round
    // trip per id in the namespace. The cap is passed *into* the backend so the
    // reads it saves never happen.
    let limit = params.limit.unwrap_or(DEFAULT_RAW_LIST_LIMIT);
    match backend.list_raw_detailed(&ns, prefix, limit).await {
        Ok(listing) => {
            // Report the store's real size whenever the listing was trimmed: a
            // caller capped at `limit` still needs to know the list was longer,
            // or a bounded read of a bigger namespace reads exactly like a
            // complete one.
            let truncated = listing.total > listing.items.len();
            (
                StatusCode::OK,
                Json(ListRawResponse {
                    items: listing.items,
                    total: truncated.then_some(listing.total),
                }),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("list failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn get_raw_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.get_raw(&ns, &id).await {
        Ok(Some(raw)) => {
            // Metadata only. The bytes travel on the content route instead, so a
            // caller can read `payload_length` and decide whether the payload
            // fits its budget before pulling it across -- a route that answered
            // with the bytes would make that decision impossible, because the
            // transfer is already spent by the time the size is known. The store
            // keeps the payload either way; this route just declines to move it.
            (
                StatusCode::OK,
                Json(json!({
                    "id": raw.id,
                    "content_type": raw.content_type,
                    "payload_length": raw.payload.len(),
                    "created_at": raw.created_at,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "raw source not found"})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("retrieve failed: {}", e)})),
        )
            .into_response(),
    }
}

/// The raw source's bytes, inline in the response body.
///
/// The payload crosses as UTF-8 text when it is text and base64 otherwise, with
/// `encoding` naming which form arrived -- a single field rather than both, so a
/// large payload is not sent twice for the benefit of a caller that can decode
/// one of them. `payload_length` is the length of the decoded bytes, which is
/// what a caller comparing against a budget wants, not the encoded length.
pub async fn get_raw_content_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.get_raw(&ns, &id).await {
        Ok(Some(raw)) => {
            let (encoding, payload) = encode_raw_payload_inline(&raw.payload);
            (
                StatusCode::OK,
                Json(json!({
                    "id": raw.id,
                    "namespace": raw.namespace,
                    "content_type": raw.content_type,
                    "payload_length": raw.payload.len(),
                    "encoding": encoding,
                    "payload": payload,
                    "created_at": raw.created_at,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "raw source not found"})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("retrieve failed: {}", e)})),
        )
            .into_response(),
    }
}

/// A URL the object store serves the raw source's bytes from, for a caller that
/// can reach the store directly and would rather not pull the payload through
/// this process.
///
/// `503` when the backend keeps no signable store, `500` when signing failed --
/// the two are separated because "this deployment has no second read path" and
/// "the store refused to sign" send the reader to different places.
pub async fn get_raw_url_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    // A short window: the URL carries the object store's signature and is meant
    // to be used at once. A long one would leave a working link to the stored
    // bytes circulating past the request that asked for it.
    // cap: fixed — lifetime of the signed URL for stored bytes: long enough for the request that asked, short enough that a working link does not circulate
    // keep: 删掉后签名 URL 永不过期，一个还在流传的工作链接就能一直读这些字节；由「长到够那次请求、短到链接不再流通」兜住
    const EXPIRY_SECS: u64 = 300;
    match backend.presign_raw(&ns, &id, EXPIRY_SECS).await {
        Ok(Some(url)) => (
            StatusCode::OK,
            Json(json!({ "id": id, "namespace": ns, "url": url, "expires_in": EXPIRY_SECS })),
        )
            .into_response(),
        Ok(None) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "this memory backend keeps no signable object store; \
                          read the content route instead"
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("presign failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn stats_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    let metrics = backend.metrics();
    (
        StatusCode::OK,
        Json(json!({
            "raw_archived": metrics.raw_archived,
            "raw_retrieved": metrics.raw_retrieved,
            "schema_stored": metrics.schema_stored,
            "schema_searched": metrics.schema_searched,
            "summary_stored": metrics.summary_stored,
            "summary_searched": metrics.summary_searched,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct MetricsQuery {
    #[serde(default = "default_seconds")]
    pub seconds: u64,
}

fn default_seconds() -> u64 {
    cog_core::day::SECONDS_PER_MINUTE as u64
}

#[derive(Debug, Serialize)]
pub struct MetricsResponse {
    pub counters: Vec<MetricSampleView>,
    pub histograms: Vec<MetricSampleView>,
}

#[derive(Debug, Serialize)]
pub struct MetricSampleView {
    pub timestamp: String,
    pub operation: String,
    pub value: f64,
}

fn to_views(samples: Vec<MetricSample>) -> Vec<MetricSampleView> {
    samples
        .into_iter()
        .map(|s| MetricSampleView {
            timestamp: s.timestamp.to_rfc3339(),
            operation: s
                .labels
                .get(crate::LABEL_OPERATION)
                .cloned()
                .unwrap_or_default(),
            value: s.value,
        })
        .collect()
}

pub async fn delete_raw_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.delete_raw(&ns, &id).await {
        Ok(()) => (StatusCode::NO_CONTENT, Json(json!({"deleted": id}))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("delete failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn delete_schema_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.delete_schema(&ns, &id).await {
        Ok(()) => (StatusCode::NO_CONTENT, Json(json!({"deleted": id}))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("delete failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn delete_summary_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Path(id): Path<String>,
) -> Response {
    let ns = effective_ns(claims_ref(&claims));
    let backend = match state.memory_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "memory backend disabled"})),
            )
                .into_response();
        }
    };

    match backend.delete_summary(&ns, &id).await {
        Ok(()) => (StatusCode::NO_CONTENT, Json(json!({"deleted": id}))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("delete failed: {}", e)})),
        )
            .into_response(),
    }
}

pub async fn metrics_handler(
    State(state): State<Arc<GatewayState>>,
    Query(params): Query<MetricsQuery>,
) -> Response {
    let mb = match state.metrics_backend.as_ref() {
        Some(b) => b,
        None => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "metrics backend disabled"})),
            )
                .into_response();
        }
    };

    let end = chrono::Utc::now();
    let start = end - chrono::Duration::seconds(params.seconds as i64);

    let counters = match mb
        .query_counter_range("memory_operations_total", start, end)
        .await
    {
        Ok(samples) => to_views(samples),
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("query counters failed: {}", e)})),
            )
                .into_response();
        }
    };

    let histograms = match mb
        .query_histogram_range("memory_operation_latency_ms", start, end)
        .await
    {
        Ok(samples) => to_views(samples),
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("query histograms failed: {}", e)})),
            )
                .into_response();
        }
    };

    (
        StatusCode::OK,
        Json(MetricsResponse {
            counters,
            histograms,
        }),
    )
        .into_response()
}

use serde_json::json;

/// 写回一份已经判好的记忆。
///
/// 这份判词是谁下的、依据哪份原料，由请求体自己说（`judged_by` 与
/// `raw_id`），不由一个专属执行者名代说——判断可以由任何一位员工做出，
/// 服务端只补机械部分：id、来源归属、嵌入、去重。
pub async fn judged_write_handler(
    State(state): State<Arc<GatewayState>>,
    claims: Option<axum::Extension<cog_core::Claims>>,
    Json(judged): Json<serde_json::Value>,
) -> Response {
    let Some(writer) = state.memory_entry_writer.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "memory entry writer not wired"})),
        )
            .into_response();
    };

    let ns = effective_ns(claims_ref(&claims));
    match writer.write_judged(&ns, &judged).await {
        Ok(report) => (
            StatusCode::OK,
            Json(json!({
                "namespace": ns,
                "schema_written": report.schema_written,
                "summary_written": report.summary_written,
            })),
        )
            .into_response(),
        // 判词本身不合格（空判词、raw_id 不合法）：调用方能改，所以是 400。
        Err(cog_core::SFError::Validation(reason)) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("judged write failed: {e}")})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::claims;

    #[test]
    fn ns_falls_back_to_default_without_claims() {
        assert_eq!(effective_ns(None), DEFAULT_NS);
    }

    #[test]
    fn ns_falls_back_to_default_with_empty_workspaces() {
        let c = claims(&[]);
        assert_eq!(effective_ns(Some(&c)), DEFAULT_NS);
    }

    #[test]
    fn ns_derives_from_first_workspace() {
        let c = claims(&["ws-alpha", "ws-beta"]);
        assert_eq!(effective_ns(Some(&c)), "ws-alpha");
    }

    #[test]
    fn an_archive_write_is_not_silently_read_as_a_learning_write() {
        // 缺省仍是 learn：不带 purpose 的老调用方行为不变。
        assert_eq!(IngestPurpose::parse(""), Ok(IngestPurpose::Learn));
        assert_eq!(IngestPurpose::parse("learn"), Ok(IngestPurpose::Learn));
        assert_eq!(IngestPurpose::parse("archive"), Ok(IngestPurpose::Archive));
        assert_eq!(
            IngestPurpose::parse(" archive "),
            Ok(IngestPurpose::Archive)
        );
        // 认不出的目的不许落回 learn：落回就意味着又把工具输出的尾巴当成
        // 学习材料，回一段 200 字前缀冒充摘要。
        assert!(IngestPurpose::parse("summarize").is_err());
        assert!(IngestPurpose::parse("Archive").is_err());
    }

    #[test]
    fn a_summary_that_is_a_cut_of_the_payload_is_not_a_learning_result() {
        // 整段都在（短笔记）：摘要没有丢字节，放行。
        assert_eq!(
            truncated_learning_payload(
                0,
                "Charlie deploys to staging.",
                "Charlie deploys to staging."
            ),
            None
        );
        // 抽不出结构、摘要又是前缀、载荷更长：这正是归档载荷当初落地的格子。
        assert!(
            truncated_learning_payload(0, "first 200 chars", "first 200 chars and the rest")
                .is_some()
        );
        // 有结构时摘要只是预览，claim 在 schema 里，放行。
        assert_eq!(
            truncated_learning_payload(2, "first 200 chars", "first 200 chars and the rest"),
            None
        );
        // 改写过的摘要（LLM 抽取器）不是载荷的前缀，放行。
        assert_eq!(
            truncated_learning_payload(0, "Alice and Bob met", "the full transcript ..."),
            None
        );
    }
}

// ── 存储面的同源派生投影读法（REST 与 WS `state@cursor(storage_console)` 共用） ──

pub async fn read_raw_list(
    state: &GatewayState,
    ns: &str,
    prefix: Option<&str>,
    limit: Option<usize>,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let backend = state
        .memory_backend
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::service_unavailable("memory backend disabled"))?;
    let limit = limit.unwrap_or(DEFAULT_RAW_LIST_LIMIT);
    let listing = backend
        .list_raw_detailed(ns, prefix, limit)
        .await
        .map_err(|e| crate::error::ApiError::internal(format!("list failed: {e}")))?;
    let truncated = listing.total > listing.items.len();
    Ok(json!({
        "items": listing.items,
        "total": truncated.then_some(listing.total),
    }))
}

pub async fn read_stats(state: &GatewayState) -> Result<serde_json::Value, crate::error::ApiError> {
    let backend = state
        .memory_backend
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::service_unavailable("memory backend disabled"))?;
    let metrics = backend.metrics();
    Ok(json!({
        "raw_archived": metrics.raw_archived,
        "raw_retrieved": metrics.raw_retrieved,
        "schema_stored": metrics.schema_stored,
        "schema_searched": metrics.schema_searched,
        "summary_stored": metrics.summary_stored,
        "summary_searched": metrics.summary_searched,
    }))
}

pub async fn read_metrics(
    state: &GatewayState,
    seconds: u64,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let mb = state
        .metrics_backend
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::service_unavailable("metrics backend disabled"))?;
    let end = chrono::Utc::now();
    let start = end - chrono::Duration::seconds(seconds as i64);
    let counters = mb
        .query_counter_range("memory_operations_total", start, end)
        .await
        .map_err(|e| crate::error::ApiError::internal(format!("query counters failed: {e}")))?;
    let histograms = mb
        .query_histogram_range("memory_operation_latency_ms", start, end)
        .await
        .map_err(|e| crate::error::ApiError::internal(format!("query histograms failed: {e}")))?;
    Ok(json!({ "counters": to_views(counters), "histograms": to_views(histograms) }))
}

pub async fn read_schema(
    state: &GatewayState,
    ns: &str,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let backend = state
        .memory_backend
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::service_unavailable("memory backend disabled"))?;
    let entries = backend
        .list_schema(ns)
        .await
        .map_err(|e| crate::error::ApiError::internal(format!("list failed: {e}")))?;
    let items: Vec<SchemaResult> = entries
        .into_iter()
        .map(|e| SchemaResult {
            id: e.id,
            kind: e.kind.as_str().to_string(),
            name: e.name,
            key: e.key,
            confidence: e.confidence,
        })
        .collect();
    Ok(serde_json::to_value(SchemaListResponse { results: items })
        .unwrap_or(serde_json::Value::Null))
}

pub async fn read_summary(
    state: &GatewayState,
    ns: &str,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let backend = state
        .memory_backend
        .as_ref()
        .ok_or_else(|| crate::error::ApiError::service_unavailable("memory backend disabled"))?;
    let entries = backend
        .list_summary(ns)
        .await
        .map_err(|e| crate::error::ApiError::internal(format!("list failed: {e}")))?;
    let items: Vec<SummaryResult> = entries
        .into_iter()
        .map(|e| SummaryResult {
            id: e.id,
            text: e.text,
            score: 0.0,
            confidence: e.confidence,
        })
        .collect();
    Ok(serde_json::to_value(SummaryListResponse { results: items })
        .unwrap_or(serde_json::Value::Null))
}
