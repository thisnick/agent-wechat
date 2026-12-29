//! Favorites: the list, one favorite and the tags, read from the account's
//! official profile, and adding chat messages, text or notes, editing a
//! note's text, deleting favorites, starring them and changing tags on WeChat.
//! Reading the list's first page also starts reading changes from WeChat in
//! the background, as opening the Favorites view does. A change is sent once
//! and never retried; see `wechat_core`'s `favorites_writes.rs` and
//! `favorites_add.rs`.
use super::*;
use axum::routing::{patch, put};
pub(crate) use wechat_core::FavoriteNoteInput;
use wechat_core::{
    FavoriteAdd, FavoriteChange, FavoriteFilter, FavoriteList, FavoriteNoteChange, FavoriteTagName,
    FavoriteTags, FavoriteTagsChange, FavoriteType,
};
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/favorites", get(list).post(add))
        .api_route(
            "/v1/accounts/{a}/favorites/{id}",
            get(item).patch(update).delete(delete),
        )
        .api_route("/v1/accounts/{a}/favorites/{id}/note", put(set_note))
        .api_route("/v1/accounts/{a}/favorites/{id}/send", post(send_note))
        .api_route(
            "/v1/accounts/{a}/favorites/{id}/channels/content",
            get(channels_content),
        )
        .api_route(
            "/v1/accounts/{a}/favorites/{id}/items/{dataId}/media",
            get(item_media),
        )
        .api_route(
            "/v1/accounts/{a}/favorites/{id}/items/{dataId}/media-transfers",
            post(item_media_transfer),
        )
        .api_route("/v1/accounts/{a}/favorite-tags", get(tags))
        .api_route(
            "/v1/accounts/{a}/favorite-tags/{id}",
            patch(rename_tag).delete(delete_tag),
        )
}

/// What to add to Favorites: a chat message, a piece of text on its own, or a
/// note. Give exactly one of the three.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FavoriteAddInput {
    /// ID of a message, from the message list: a text, link, location,
    /// picture or video. Adding a message that is already a favorite moves
    /// that favorite to the top, as WeChat does.
    #[serde(default)]
    message_id: Option<String>,
    /// Text to save as a text favorite of its own, from no chat, as the
    /// official client saves such text (at most 512 KiB). Adding the same text
    /// again moves its favorite to the top.
    #[serde(default)]
    text: Option<String>,
    /// A note to make, as WeChat's note editor makes one. Each add makes a new
    /// note, even with the same text.
    #[serde(default)]
    note: Option<FavoriteNoteInput>,
}

/// A change to a favorite: tags to add and to remove, sent to WeChat together,
/// or its star. Give tags or `starred`, not both.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FavoriteTagsUpdate {
    /// Tags to add: a stored tag's ID, or a name. A name no stored tag has
    /// creates the tag; it may have at most 28 characters.
    #[serde(default)]
    add_tags: Vec<FavoriteTagName>,
    /// Tags to remove: a stored tag's ID or exact name.
    #[serde(default)]
    remove_tags: Vec<FavoriteTagName>,
    /// True to star the favorite, false to take its star away.
    #[serde(default)]
    starred: Option<bool>,
}

/// A tag's new name.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FavoriteTagUpdate {
    /// The new name, 1 to 28 characters.
    name: String,
}

/// A favorite or tag ID from the path; anything else is not found.
pub(crate) fn path_id(id: &str, missing: wechat_error::ErrorCode) -> ApiResult<u32> {
    Ok(id
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
        .ok_or_else(|| anyhow::Error::from(missing))?)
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
    /// Only starred favorites (`true`), or only unstarred favorites (`false`).
    /// Items whose star status is unknown (`starred: null`) are left out.
    starred: Option<bool>,
    /// Search saved favorites locally without syncing from WeChat (up to 256 bytes;
    /// whitespace-separated terms must all match). The name `query` is accepted too.
    #[serde(alias = "query")]
    search: Option<String>,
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
        starred: query.starred,
        search: query.search,
        limit: query.limit,
        cursor: query.cursor,
    };
    // Core reads in a read view, like messages: a pinned snapshot that the
    // daemon's own writes don't disturb.
    Ok(Json(app.core.favorites(&a, &filter).await?))
}

async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<FavoriteAddInput>,
) -> ApiResult<Json<FavoriteAdd>> {
    c.require(Some(&a), "admin")?;
    let add = match (input.message_id, input.text, input.note) {
        (Some(message_id), None, None) => app.core.add_favorite(&a, &message_id).await?,
        (None, Some(text), None) => app.core.add_favorite_text(&a, &text).await?,
        (None, None, Some(note)) => app.core.add_favorite_note_input(&a, &note).await?,
        _ => return Err(anyhow::Error::from(codes::INVALID_REQUEST).into()),
    };
    Ok(Json(add))
}

#[cfg(test)]
pub(crate) const SEND_ROUTES: &[crate::http_route_types::Route] = {
    use crate::http_route_types::{Body, Idempotency, Route, Scope};
    &[Route {
        method: "POST",
        path: "/v1/accounts/{a}/favorites/{id}/send",
        id: "sendFavoriteNote",
        tag: "favorites",
        scope: Scope::All(&["read", "send", "media"]),
        idempotency: Idempotency::Required,
        request: Body::Type("FavoriteSendInput"),
        query: Body::None,
        response: Body::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Send a saved note as a native card to one chat.",
    }]
};

/// Send one synced Favorites note as a native card to a single chat.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FavoriteSendInput {
    /// Chat ID that will receive the note card.
    destination: String,
}

async fn send_note(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<FavoriteSendInput>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    for scope in ["read", "send", "media"] {
        c.require(Some(&a), scope)?;
    }
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    let op = app
        .core
        .forwards(&a)
        .send_note(idempotency_key(&headers)?, id, input.destination)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(op).map_err(anyhow::Error::from)?,
        )?,
    ))
}

async fn item(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::Favorite>> {
    c.require(Some(&a), "read")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    Ok(Json(app.core.favorite(&a, id).await?))
}

async fn channels_content(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    method: axum::http::Method,
    headers: HeaderMap,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<crate::moments::MomentMediaQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let _ = &q.ticket;
    if let Some(filename) = q.filename.as_deref() {
        crate::media_tickets::validate_download_filename(filename)?;
    }
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    let thumb = q.variant == Some(crate::moments::MomentMediaVariant::Thumb);
    let range_request = crate::moments::media_range_request(&method, &headers);
    let stream = app
        .core
        .favorite_channels_media_stream(&a, id, thumb, range_request)
        .await?;
    let prefix = format!("favorite-{id}-channels");
    crate::moments::media_stream_response(
        stream,
        &headers,
        method == axum::http::Method::HEAD,
        &q,
        &prefix,
    )
}

async fn item_media(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, data_id)): Path<(String, String, String)>,
) -> ApiResult<Json<contracts::NativeMediaAssets>> {
    c.require(Some(&a), "media")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    let items = app
        .core
        .media(&a)
        .favorite_item_assets(id, &data_id)
        .await?;
    Ok(Json(contracts::NativeMediaAssets { items }))
}

async fn item_media_transfer(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, data_id)): Path<(String, String, String)>,
    Json(input): Json<wechat_core::FavoriteMediaTransferRequest>,
) -> ApiResult<(StatusCode, Json<wechat_core::media_types::MediaJob>)> {
    c.require(Some(&a), "media")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    let job = app
        .core
        .media(&a)
        .favorite_item_transfer(id, &data_id, input)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn tags(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<FavoriteTags>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.favorite_tags(&a).await?))
}

async fn delete(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<FavoriteChange>> {
    c.require(Some(&a), "admin")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    Ok(Json(app.core.delete_favorite(&a, id).await?))
}

async fn update(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<FavoriteTagsUpdate>,
) -> ApiResult<Json<FavoriteTagsChange>> {
    c.require(Some(&a), "admin")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    let (add, remove) = (input.add_tags, input.remove_tags);
    let change = match input.starred {
        None => app.core.update_favorite_tags(&a, id, add, remove).await?,
        // Tags and a star are separate requests to WeChat: one that fails
        // would leave the other's outcome out of the answer.
        Some(starred) if add.is_empty() && remove.is_empty() => {
            app.core.star_favorite(&a, id, starred).await?
        }
        Some(_) => return Err(anyhow::Error::from(codes::INVALID_REQUEST).into()),
    };
    Ok(Json(change))
}

async fn set_note(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<FavoriteNoteInput>,
) -> ApiResult<Json<FavoriteNoteChange>> {
    c.require(Some(&a), "admin")?;
    let id = path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    Ok(Json(
        app.core.edit_favorite_note_input(&a, id, &input).await?,
    ))
}

async fn rename_tag(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<FavoriteTagUpdate>,
) -> ApiResult<Json<FavoriteChange>> {
    c.require(Some(&a), "admin")?;
    let id = path_id(&id, codes::FAVORITE_TAG_NOT_FOUND)?;
    Ok(Json(
        app.core.rename_favorite_tag(&a, id, input.name).await?,
    ))
}

async fn delete_tag(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<FavoriteChange>> {
    c.require(Some(&a), "admin")?;
    let id = path_id(&id, codes::FAVORITE_TAG_NOT_FOUND)?;
    Ok(Json(app.core.delete_favorite_tag(&a, id).await?))
}

#[cfg(test)]
#[path = "favorites_tests.rs"]
mod tests;
