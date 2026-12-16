//! Unified single-message and batch forwarding routes (`NativeOperation`, `kind: "message_forward"`).
//! Every handler reaches the account through `ForwardAccount`.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/forwards", post(forward_messages))
        .api_route(
            "/v1/accounts/{a}/forwards/by-idempotency-key",
            get(forward_by_key),
        )
}

/// Query parameters for looking up a message-forward operation by its idempotency key.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ForwardKeyQuery {
    /// The `Idempotency-Key` originally supplied when creating the forward operation, up to 200 characters.
    key: String,
}

async fn forward_messages(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::MessageForwardRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    c.require(Some(&a), "send")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let key = idempotency_key(&headers)?;
    let operation = app
        .core
        .forwards(&a)
        .forward(key, input, allow_media)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
}

async fn forward_by_key(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<ForwardKeyQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    c.require(Some(&a), "send")?;
    if q.key.is_empty() || q.key.len() > 200 || q.key.chars().any(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_idempotency_key",
        ));
    }
    let operation = app.core.forwards(&a).by_key(&q.key).await?;
    checked::<contracts::NativeOperation>(
        serde_json::to_value(operation).map_err(anyhow::Error::from)?,
    )
}

#[cfg(test)]
#[path = "forwards_tests.rs"]
mod tests;
