//! Recalling messages this account sent: one by its ID, or several of one chat.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/messages/{id}/recall",
            post(recall_message),
        )
        .api_route("/v1/accounts/{a}/messages/recall", post(recall_messages))
}

/// Request to recall several messages this account sent in one chat.
#[derive(Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeRecallBatchRequest {
    /// The messages to recall, all in the same chat: 1 to 100, each named once. If any of them can't
    /// be found or its `serverId` doesn't match, nothing is recalled.
    pub messages: Vec<wechat_core::RecallTarget>,
}

/// The recalls of one batch request.
#[derive(Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeRecallBatch {
    /// One operation per message, in the order of the request. Poll each one: messages of the same
    /// batch can end differently.
    pub items: Vec<contracts::NativeOperation>,
}

fn is_server_id(value: &str) -> bool {
    value
        .parse::<u64>()
        .is_ok_and(|id| id > 0 && id.to_string() == value)
}

async fn recall_message(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeRecallRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    if !is_server_id(&input.server_id) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_recall_server_id",
        ));
    }
    let operation = app
        .core
        .recall_message(&a, &id, &input.server_id, key)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
}

async fn recall_messages(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<NativeRecallBatchRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    if input
        .messages
        .iter()
        .any(|target| !is_server_id(&target.server_id))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_recall_server_id",
        ));
    }
    let operations = app.core.recall_messages(&a, input.messages, key).await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<NativeRecallBatch>(json!({ "items": operations }))?,
    ))
}

#[cfg(test)]
#[path = "recalls_tests.rs"]
mod tests;
