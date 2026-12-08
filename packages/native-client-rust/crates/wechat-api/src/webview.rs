//! Authenticated web-page URL upgrade (`geta8key`) for the built-in web viewer.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new().api_route("/v1/accounts/{a}/webview/a8key", post(resolve))
}

pub(crate) fn declarations() -> [String; 3] {
    use ts_rs::TS;
    [
        wechat_core::WebA8KeyResolveRequest::decl(),
        wechat_core::WebA8KeyHttpHeader::decl(),
        wechat_core::WebA8KeyResolution::decl(),
    ]
}

async fn resolve(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(body): Json<wechat_core::WebA8KeyResolveRequest>,
) -> ApiResult<Json<wechat_core::WebA8KeyResolution>> {
    c.require(Some(&a), "read")?;
    match app.core.resolve_web_a8key(&a, body).await {
        Ok(resolved) => Ok(Json(resolved)),
        Err(error) => {
            let msg = error.to_string();
            if msg.contains("web_url_invalid") || msg.contains("web_peer_invalid") {
                Err(ApiError(StatusCode::BAD_REQUEST, "invalid_request"))
            } else {
                Err(error.into())
            }
        }
    }
}
