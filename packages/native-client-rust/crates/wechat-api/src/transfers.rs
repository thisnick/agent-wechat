//! Accepting and refusing a received transfer: actions on the message that
//! carries it.
use super::*;
use wechat_core::TransferAction;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/messages/{id}/transfer/accept",
            post(accept),
        )
        .api_route(
            "/v1/accounts/{a}/messages/{id}/transfer/refuse",
            post(refuse),
        )
}
async fn accept(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<contracts::NativeTransferActionRequest>,
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    act(app, c, a, id, input, TransferAction::Accept).await
}
async fn refuse(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<contracts::NativeTransferActionRequest>,
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    act(app, c, a, id, input, TransferAction::Refuse).await
}
async fn act(
    app: App,
    c: Claims,
    a: String,
    id: String,
    input: contracts::NativeTransferActionRequest,
    action: TransferAction,
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    c.require(Some(&a), "admin")?;
    let result = app
        .core
        .act_on_transfer(&a, &id, &input.server_id, action)
        .await?;
    Ok(Json(result))
}
