//! Reading the Official Account article a saved message, favorite or Moments post links to.
use super::*;
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/messages/{id}/article", get(article))
        .api_route(
            "/v1/accounts/{a}/favorites/{id}/article",
            get(favorite_article),
        )
        .api_route("/v1/accounts/{a}/moments/{id}/article", get(moment_article))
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

async fn favorite_article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    let id = crate::favorites::path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    Ok(Json(app.core.favorite_article(&a, id).await?))
}

async fn moment_article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.moment_article(&a, &id).await?))
}
