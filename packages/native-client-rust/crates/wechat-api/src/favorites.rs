//! Favorites, read-only: the list, one favorite and the tags, read from the
//! account's official profile. Reading the list's first page also starts
//! reading changes from WeChat in the background, as opening the Favorites
//! view does.
use super::*;
use wechat_core::{FavoriteFilter, FavoriteList, FavoriteTags, FavoriteType};
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/favorites", get(list))
        .api_route("/v1/accounts/{a}/favorites/{id}", get(item))
        .api_route("/v1/accounts/{a}/favorite-tags", get(tags))
}

/// Filters and paging for the Favorites list.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FavoriteQuery {
    /// Only favorites of this type, such as `link` or `chat_history`. `other` is refused.
    #[serde(rename = "type")]
    favorite_type: Option<FavoriteType>,
    /// Only favorites with this tag ID, from `GET /favorite-tags`.
    tag: Option<u32>,
    /// Page size, from 1 to 200. The default is 50.
    limit: Option<usize>,
    /// `nextCursor` from the previous page of the same filters.
    cursor: Option<String>,
}

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(query): Query<FavoriteQuery>,
) -> ApiResult<Json<FavoriteList>> {
    c.require(Some(&a), "read")?;
    let filter = FavoriteFilter {
        favorite_type: query.favorite_type,
        tag: query.tag,
        limit: query.limit,
        cursor: query.cursor,
    };
    let core = app.core.clone();
    Ok(Json(
        work(move || {
            core.store.account(&a)?;
            core.favorites(&a, &filter)
        })
        .await?,
    ))
}

async fn item(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::Favorite>> {
    c.require(Some(&a), "read")?;
    let id = id
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| anyhow::Error::from(codes::FAVORITE_NOT_FOUND))?;
    let core = app.core.clone();
    Ok(Json(work(move || core.favorite(&a, id)).await?))
}

async fn tags(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<FavoriteTags>> {
    c.require(Some(&a), "read")?;
    let core = app.core.clone();
    Ok(Json(work(move || core.favorite_tags(&a)).await?))
}
