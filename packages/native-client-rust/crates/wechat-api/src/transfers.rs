//! Transfers: the pending list, and accepting or refusing a received transfer
//! through the message that carries it.
use super::*;
use wechat_core::TransferAction;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/transfers", get(pending))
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
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    act(app, c, a, id, TransferAction::Accept).await
}
async fn refuse(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    act(app, c, a, id, TransferAction::Refuse).await
}
async fn act(
    app: App,
    c: Claims,
    a: String,
    id: String,
    action: TransferAction,
) -> ApiResult<Json<wechat_core::TransferActionResult>> {
    c.require(Some(&a), "admin")?;
    let result = app
        .core
        .act_on_transfer(&a, &id, action)
        .await?;
    Ok(Json(result))
}
async fn pending(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<contracts::NativeTransferQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let value = app
        .core
        .read(&a.clone(), move |core| {
            core.pending_transfers(&a, q.direction)
        })
        .await?;
    checked::<contracts::NativeTransferPage>(value)
}
