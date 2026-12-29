//! Reading several saved messages by local ID in one request.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use serde::{Deserialize, Serialize};

/// Most IDs one batch message read accepts.
pub const MAX_MESSAGE_BATCH: usize = 100;

pub(super) fn routes() -> Router<App> {
    Router::new().api_route("/v1/accounts/{a}/messages/batch", post(messages_batch))
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/messages/batch",
        id: "messagesBatch",
        tag: "messages",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::Type("NativeMessageBatchRequest"),
        query: Body::None,
        response: Body::Type("NativeMessageBatch"),
        status: 200,
        sdk: &[
            ("request", "NativeMessageBatchRequest"),
            ("response", "NativeMessageBatch"),
        ],
        summary: "Read 1 to 100 saved messages by local ID from one profile snapshot without downloading anything. Found messages are returned in the order given; IDs not saved locally are listed in `missingIds`.",
    },
];

/// Saved messages to read in one snapshot.
#[derive(Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeMessageBatchRequest {
    /// IDs of the saved messages to read, from 1 to 100, from `GET /messages`
    /// or `GET /threads/{thread}/messages`. Each ID is looked up on this account only.
    pub message_ids: Vec<String>,
}

/// Saved messages found by a batch message read.
#[derive(Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeMessageBatch {
    /// The messages found, each in the same shape as `GET /messages/{id}` and in
    /// the order their IDs were first given in `messageIds`.
    pub items: Vec<contracts::NativeMessage>,
    /// Requested IDs that could not be read from saved local history: not saved
    /// on this profile, no longer stored, or not a valid message ID of this
    /// profile. Listed once each, in their first requested position.
    pub missing_ids: Vec<String>,
    /// Fingerprint of the saved profile data this batch was read from, as on a
    /// message list page.
    pub source_generation: String,
    /// Which saved databases this batch covered, as on a message list page.
    #[ts(type = "unknown")]
    pub coverage: Value,
}

async fn messages_batch(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<NativeMessageBatchRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    if input.message_ids.is_empty()
        || input.message_ids.len() > MAX_MESSAGE_BATCH
        || input.message_ids.iter().any(|id| id.len() > 8192)
    {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let value = app
        .core
        .read(&a.clone(), move |core| {
            core.messages_batch(&a, &input.message_ids)
        })
        .await
        .map_err(ApiError::from)?;
    checked::<NativeMessageBatch>(value)
}

#[cfg(test)]
#[path = "message_batch_tests.rs"]
mod tests;
