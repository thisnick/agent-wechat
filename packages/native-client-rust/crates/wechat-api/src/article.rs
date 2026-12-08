//! Reading the Official Account article a saved message links to.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new().api_route("/v1/accounts/{a}/messages/{id}/article", get(article))
}

pub(crate) fn declarations() -> [String; 1] {
    use ts_rs::TS;
    [wechat_core::MessageArticle::decl()]
}

async fn article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.message_article(&a, &id).await?))
}
