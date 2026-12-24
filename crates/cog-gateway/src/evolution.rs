//! Gateway handlers for the self-evolution admin API.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive},
        IntoResponse, Response, Sse,
    },
    Json,
};
use cog_core::EvolutionMetricsSnapshot;
use serde_json::json;
use std::sync::Arc;

/// List all known evolution artifacts, and say which queue the list came from.
///
/// The queue a listing reads is not the same directory in every process: it is
/// resolved against each process's own working directory, and each deployment
/// mounts a different volume at it. Without the provenance, an empty list from a
/// process that cannot see the queue is indistinguishable from an empty queue,
/// and those two call for opposite things.
/// 演化变更队列读法（同源派生投影与 REST 共用）。
pub async fn read_evolution_changes(
    state: &Arc<crate::GatewayState>,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let Some(admin) = state.evolution_admin.as_ref() else {
        return Err(crate::error::ApiError::service_unavailable(
            "evolution_admin_not_configured",
        ));
    };
    let changes = admin
        .list_changes()
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
    let queue = match admin.change_queue_view().await {
        Ok(queue) => queue,
        Err(e) => {
            tracing::warn!(error = %e, "could not read the change queue's provenance");
            None
        }
    };
    Ok(json!({ "changes": changes, "queue": queue }))
}

pub async fn list_changes_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    match read_evolution_changes(&state).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// Apply a single change and run the workspace test suite.
pub async fn apply_change_handler(
    State(state): State<Arc<crate::GatewayState>>,
    Path(change_id): Path<String>,
) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.apply_change(&change_id).await {
            Ok(result) => (StatusCode::OK, Json(result)).into_response(),
            Err(e) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "apply_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// Evaluate an artifact-level policy candidate.
/// An Adopt verdict stages the candidate at AwaitingReview; approving the
/// returned change id hot-swaps the policy version.
pub async fn evaluate_policy_handler(
    State(state): State<Arc<crate::GatewayState>>,
    Json(req): Json<cog_core::PolicyEvalRequest>,
) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.evaluate_policy(req).await {
            Ok(info) => (StatusCode::OK, Json(info)).into_response(),
            Err(e) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "policy_eval_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// Approve a change held at AwaitingReview (manual_approve human gate),
/// then commit, build, and optionally switch to it.
pub async fn approve_change_handler(
    State(state): State<Arc<crate::GatewayState>>,
    Path(change_id): Path<String>,
) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.approve_change(&change_id).await {
            Ok(result) => (StatusCode::OK, Json(result)).into_response(),
            Err(e) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "approve_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// Commit, build, and optionally switch to a change.
pub async fn deploy_change_handler(
    State(state): State<Arc<crate::GatewayState>>,
    Path(change_id): Path<String>,
) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.deploy_change(&change_id).await {
            Ok(result) => (StatusCode::OK, Json(result)).into_response(),
            Err(e) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "deploy_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// 构建跑次：每一次为哪条变更构建、怎么结束的、花了多久。
///
/// 与 `/metrics` 那几族计数并排读：计数说这类变更一共花了多少主机时间，行说
/// 这一次是谁、什么时候、以什么结局结束。窗口是演进进程内存里的，重启清零，
/// 所以这一格回答的是「这一轮构建过什么」，不是「历史」。
/// 构建跑次同源派生投影读法（REST 与 WS `state@cursor(delivery)` 共用）。
pub async fn read_build_runs(
    state: &Arc<crate::GatewayState>,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let Some(admin) = state.evolution_admin.as_ref() else {
        return Err(crate::error::ApiError::service_unavailable(
            "evolution_admin_not_configured",
        ));
    };
    let view = admin
        .build_runs(BUILD_RUN_ROWS_ASKED)
        .await
        .map_err(|e| crate::error::ApiError::service_unavailable(e.to_string()))?;
    Ok(serde_json::to_value(view).unwrap_or(serde_json::Value::Null))
}

pub async fn build_runs_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    match read_build_runs(&state).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// 这一面一次要多少行。窗口本身比较浅，这个数比窗口大，意思是「把整个窗口都给我」，
/// 而不是「只要最新的这么多」。
// cap: fixed — 一次问多少行构建记录；界的是单次响应的体积，不是「只要最新的这么多」
// keep: 删掉后单次响应体积无界，一次问把整段构建历史搬出来；由「界的是单次响应的体积」兜住
pub(crate) const BUILD_RUN_ROWS_ASKED: usize = 200;

/// 演进事件流的保活间隔：15s。
///
/// 流要穿过 ingress 与各种中间代理，它们的空闲上限普遍按 30s～60s 设；保活
/// 比最短的那个更密，才不会被当成空闲连接掐掉。
// cap: fixed — 心跳要比最短的空闲判定更密，才不会被当成空闲连接掐掉
// keep: 删掉后空闲连接被中间层按空闲掐掉，事件流在读者眼里无故断开；由「心跳要比最短的空闲判定更密」兜住
const SSE_KEEP_ALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Return the current self-evolution counters from the D5 observable metrics.
/// 演化计数读法（同源派生投影与 REST 共用）。
pub async fn read_evolution_metrics(state: &Arc<crate::GatewayState>) -> EvolutionMetricsSnapshot {
    let mut snapshot = EvolutionMetricsSnapshot {
        events_total: 0,
        events_failed: 0,
        changes_applied: 0,
        changes_failed: 0,
    };
    for observable in &state.observables {
        match observable.collect_metrics("D5").await {
            Ok(metrics) => {
                for m in metrics {
                    match m.name.as_str() {
                        "evolution_event_total" => snapshot.events_total = m.value as u64,
                        "evolution_event_failed_total" => snapshot.events_failed = m.value as u64,
                        "evolution_change_applied_total" => {
                            snapshot.changes_applied = m.value as u64
                        }
                        "evolution_change_failed_total" => snapshot.changes_failed = m.value as u64,
                        _ => {}
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "Failed to collect D5 metrics from observable");
            }
        }
    }
    snapshot
}

pub async fn metrics_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    (StatusCode::OK, Json(read_evolution_metrics(&state).await)).into_response()
}

/// SSE stream of change-row changes for the takeover console.
///
/// `EventSource` cannot set headers, so the JWT is accepted via the `token`
/// query parameter (same convention as `/ws`); the Authorization header is
/// also honored. Emits one JSON-encoded `EvolutionChangeInfo` per event.
pub async fn stream_handler(
    State(state): State<Arc<crate::GatewayState>>,
    req: axum::extract::Request,
) -> Response {
    let query = req.uri().query().unwrap_or("");
    let query_params = crate::parse_query_params(query);

    let token = query_params.get("token").cloned().or_else(|| {
        req.headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|auth| {
                let (scheme, value) = auth.split_once(' ')?;
                if scheme.eq_ignore_ascii_case("bearer") {
                    Some(value.to_string())
                } else {
                    None
                }
            })
    });

    let Some(token) = token else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "missing_token", "message": "JWT token required"})),
        )
            .into_response();
    };

    if let Err(e) = state.jwt_manager.verify_token(&token).await {
        tracing::warn!("evolution stream JWT verification failed: {}", e);
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "invalid_token", "message": "JWT token invalid or expired"})),
        )
            .into_response();
    }

    let Some(tx) = state.evolution_stream.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_stream_not_configured"})),
        )
            .into_response();
    };

    let rx = tx.subscribe();
    let lag_metrics = state.metrics_backend.clone();
    let stream = futures::stream::unfold(rx, move |mut rx| {
        let lag_metrics = lag_metrics.clone();
        async move {
            loop {
                match rx.recv().await {
                    Ok(row) => {
                        let data = serde_json::to_string(&row).unwrap_or_default();
                        let event = Ok::<_, std::convert::Infallible>(Event::default().data(data));
                        return Some((event, rx));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "evolution stream lagged, dropping stale rows");
                        // A browser that fell behind is a reader losing rows, not
                        // a broken stream; the counter is what turns "the stream
                        // is up" into "the stream is up and this client missed N".
                        crate::record_consumer_lag(
                            &lag_metrics,
                            crate::LAG_CONSUMER_EVOLUTION_STREAM,
                            skipped,
                        )
                        .await;
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        }
    });

    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(SSE_KEEP_ALIVE_INTERVAL)
                .text("ping"),
        )
        .into_response()
}

/// Roll back to the previously deployed binary and restart.
pub async fn rollback_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.rollback().await {
            Ok(result) => (StatusCode::OK, Json(result)).into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "rollback_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// Query parameters for the events endpoint.
#[derive(Debug, serde::Deserialize)]
pub struct EventsQuery {
    /// Maximum number of events to return (default 50).
    pub limit: Option<usize>,
}

/// List recent evolution events (newest first).
pub async fn events_handler(
    State(state): State<Arc<crate::GatewayState>>,
    axum::extract::Query(query): axum::extract::Query<EventsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(50);
    match state.evolution_admin {
        Some(ref admin) => match admin.list_events(limit).await {
            Ok(events) => (StatusCode::OK, Json(json!({ "events": events }))).into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "events_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// 自动晋级运行时开关快照（一键暂停状态）。
/// 晋级开关快照读法（同源派生投影与 REST 共用）。
pub async fn read_promotion_switch(
    state: &Arc<crate::GatewayState>,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let Some(admin) = state.evolution_admin.as_ref() else {
        return Err(crate::error::ApiError::service_unavailable(
            "evolution_admin_not_configured",
        ));
    };
    let info = admin
        .promotion_switch()
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
    Ok(serde_json::to_value(info).unwrap_or(serde_json::Value::Null))
}

pub async fn promotion_switch_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    match read_promotion_switch(&state).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// 一键暂停/恢复请求体。
#[derive(Debug, serde::Deserialize)]
pub struct PromotionSwitchRequest {
    pub paused: bool,
    #[serde(default)]
    pub note: String,
}

/// 设置自动晋级运行时暂停标志：立即生效，重启后回落到配置文件值。
pub async fn set_promotion_switch_handler(
    State(state): State<Arc<crate::GatewayState>>,
    Json(req): Json<PromotionSwitchRequest>,
) -> Response {
    match state.evolution_admin {
        Some(ref admin) => match admin.set_promotion_paused(req.paused, &req.note).await {
            Ok(info) => (StatusCode::OK, Json(info)).into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "promotion_switch_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "evolution_admin_not_configured"})),
        )
            .into_response(),
    }
}

/// 晋级台账历史（新在前），接管台晋级历史页数据源。
/// 晋级台账读法（同源派生投影与 REST 共用）。
pub async fn read_promotions(
    state: &Arc<crate::GatewayState>,
    limit: usize,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let Some(admin) = state.evolution_admin.as_ref() else {
        return Err(crate::error::ApiError::service_unavailable(
            "evolution_admin_not_configured",
        ));
    };
    let promotions = admin
        .list_promotions(limit)
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
    Ok(json!({ "promotions": promotions }))
}

pub async fn promotions_handler(
    State(state): State<Arc<crate::GatewayState>>,
    axum::extract::Query(query): axum::extract::Query<EventsQuery>,
) -> Response {
    let limit = query.limit.unwrap_or(100);
    match read_promotions(&state, limit).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}

/// 最新晋级周报（eval 长期趋势），含趋势向下告警。
/// 晋级周报读法（同源派生投影与 REST 共用）。
pub async fn read_promotion_trend(
    state: &Arc<crate::GatewayState>,
) -> Result<serde_json::Value, crate::error::ApiError> {
    let Some(admin) = state.evolution_admin.as_ref() else {
        return Err(crate::error::ApiError::service_unavailable(
            "evolution_admin_not_configured",
        ));
    };
    let report = admin
        .promotion_trend()
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
    Ok(serde_json::to_value(report).unwrap_or(serde_json::Value::Null))
}

pub async fn promotion_trend_handler(State(state): State<Arc<crate::GatewayState>>) -> Response {
    match read_promotion_trend(&state).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(e) => e.into_response(),
    }
}
