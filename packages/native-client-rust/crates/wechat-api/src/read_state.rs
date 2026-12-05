//! Marking a whole chat read.
use super::*;

/// `POST /threads/{thread}/read-state`: mark the chat read when its read-state
/// version still matches the one in the body.
pub(super) async fn mark_read(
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

#[cfg(test)]
#[path = "read_state_tests.rs"]
mod tests;
