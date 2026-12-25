//! Direct material/judgment handoff endpoint.
//!
//! Scenes outside the gateway process (the eval bridge) ask one standing
//! employee through the same `WorkItemHandoff` service the in-process scenes
//! use. The request is a [`cog_core::contract::work_item::WorkItem`]; the
//! response is its receipt with the answer, worker, elapsed time and the run's
//! events. No task row is created.

use std::sync::OnceLock;

use axum::Json;

use cog_core::contract::work_item::{WorkItem, WorkItemHandoff, WorkItemReceipt};

static HANDOFF: OnceLock<cog_core::LateService<dyn WorkItemHandoff>> = OnceLock::new();

pub fn install_late(ctx: cog_core::PluginContext) {
    let _ = HANDOFF.set(cog_core::LateService::new(ctx));
}

pub async fn answer_handler(
    Json(item): Json<WorkItem>,
) -> Result<Json<WorkItemReceipt>, crate::error::ApiError> {
    let Some(handoff) = HANDOFF.get() else {
        return Err(crate::error::ApiError::service_unavailable(
            "no work-item handoff is published in this process",
        ));
    };
    let receipt = handoff
        .answer(item)
        .await
        .map_err(|e| crate::error::ApiError::internal(e.to_string()))?;
    Ok(Json(receipt))
}
