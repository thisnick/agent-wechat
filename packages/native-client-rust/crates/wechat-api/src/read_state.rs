//! Marking a whole chat read or unread.
use super::*;
use axum::routing::put;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/threads/{thread}/read-state",
            post(mark_read),
        )
        .api_route(
            "/v1/accounts/{a}/threads/{thread}/unread-mark",
            put(mark_unread),
        )
        .layer(DefaultBodyLimit::max(128 * 1024))
}

/// `POST /threads/{thread}/read-state`: mark the chat read when its read-state
/// version still matches the one in the body.
async fn mark_read(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, thread)): Path<(String, String)>,
    Json(input): Json<contracts::NativeReadRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read-state")?;
    let result = app
        .core
        .mark_thread_read(&a, &thread, &input.expected_version)
        .await?;
    Ok(Json(result))
}

/// `PUT /threads/{thread}/unread-mark`: mark the chat unread. The request has
/// no body; marking the chat read removes the mark.
async fn mark_unread(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, thread)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::ThreadUnreadMark>> {
    c.require(Some(&a), "read-state")?;
    Ok(Json(app.core.mark_thread_unread(&a, &thread).await?))
}

#[cfg(test)]
#[path = "read_state_tests.rs"]
mod tests;
