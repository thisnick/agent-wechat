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
    headers: HeaderMap,
    Json(input): Json<contracts::NativeTransferActionRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    act(app, c, a, id, headers, input, TransferAction::Accept).await
}
async fn refuse(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeTransferActionRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    act(app, c, a, id, headers, input, TransferAction::Refuse).await
}
async fn act(
    app: App,
    c: Claims,
    a: String,
    id: String,
    headers: HeaderMap,
    input: contracts::NativeTransferActionRequest,
    action: TransferAction,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    let operation = app
        .core
        .act_on_transfer(&a, &id, &input.server_id, action, key)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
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
