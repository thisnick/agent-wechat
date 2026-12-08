//! Moments reads: the feed or one person's album, one post, and a post's
//! photo or video content. `lib.rs` registers these routes.
use super::*;
use axum::routing::delete;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/moments", get(list))
        .api_route("/v1/accounts/{a}/moments/sync", post(sync))
        .api_route("/v1/accounts/{a}/moments/{id}", get(moment).delete(remove))
        .api_route(
            "/v1/accounts/{a}/moments/{id}/like",
            post(like).delete(unlike),
        )
        .api_route("/v1/accounts/{a}/moments/{id}/comments", post(comment))
        .api_route(
            "/v1/accounts/{a}/moments/{id}/comments/{commentId}",
            delete(delete_comment),
        )
        .api_route(
            "/v1/accounts/{a}/moments/{id}/media/{index}/content",
            get(content),
        )
}

/// TypeScript declarations of the Moments payloads, which `contracts::typescript`
/// appends after its own.
pub(crate) fn declarations() -> [String; 16] {
    use ts_rs::TS;
    [
        wechat_core::Moment::decl(),
        wechat_core::MomentKind::decl(),
        wechat_core::MomentMediaItem::decl(),
        wechat_core::MomentMediaKind::decl(),
        wechat_core::MomentShare::decl(),
        wechat_core::MomentShareKind::decl(),
        wechat_core::MomentLocation::decl(),
        wechat_core::MomentLike::decl(),
        wechat_core::MomentComment::decl(),
        wechat_core::MomentReplyTo::decl(),
        wechat_core::MomentSticker::decl(),
        wechat_core::MomentPage::decl(),
        wechat_core::MomentCommentInput::decl(),
        wechat_core::MomentSyncInput::decl(),
        wechat_core::MomentSyncEvent::decl(),
        wechat_core::MomentSyncPage::decl(),
    ]
}

/// Log a Moments request that failed for a reason other than a client
/// error (a bad request, a missing token or scope, or something not found),
/// with its error chain: codes and decoder or service messages, never post
/// content.
fn logged(request: &'static str) -> impl Fn(anyhow::Error) -> anyhow::Error {
    move |error| {
        let (status, code) = crate::error_map::classify(&error);
        if !matches!(status.as_u16(), 400 | 401 | 403 | 404) {
            eprintln!("[wechat-moments] {request} request failed with {code}: {error:#}");
        }
        error
    }
}

/// Which page of Moments to list.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentsQuery {
    /// List this WeChat ID's album (the account's own included) instead of the feed.
    #[ts(optional)]
    author: Option<String>,
    /// Continue below this post ID: the previous page's `next`.
    #[ts(optional)]
    before: Option<String>,
    /// Return at most this many posts, 1 to 100 (default 20).
    #[ts(optional)]
    limit: Option<usize>,
    /// Read this page from WeChat again even when its posts are stored. The
    /// first page is always read from WeChat.
    #[ts(optional)]
    refresh: Option<bool>,
}

/// How to read one post.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentQuery {
    /// Read the post from WeChat again even when it is stored.
    #[ts(optional)]
    refresh: Option<bool>,
}

/// Which file of a post's photo or video.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentMediaQuery {
    /// `thumb` for the thumbnail (a video's cover), `full` for the photo or video (default).
    #[ts(optional)]
    variant: Option<MomentMediaVariant>,
}

/// A post media file.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MomentMediaVariant {
    /// The thumbnail.
    Thumb,
    /// The photo or video itself.
    Full,
}

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<MomentsQuery>,
) -> ApiResult<Json<wechat_core::MomentPage>> {
    c.require(Some(&a), "read")?;
    let query = wechat_core::MomentQuery::new(q.author.as_deref(), q.before.as_deref(), q.limit)?
        .with_refresh(q.refresh.unwrap_or(false));
    Ok(Json(
        app.core
            .moments_page(&a, query)
            .await
            .map_err(logged("list"))?,
    ))
}

async fn moment(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<MomentQuery>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "read")?;
    Ok(Json(
        app.core
            .moment(&a, &id, q.refresh.unwrap_or(false))
            .await
            .map_err(logged("post"))?,
    ))
}

async fn content(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, index)): Path<(String, String, String)>,
    Query(q): Query<MomentMediaQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let index: usize = index
        .parse()
        .ok()
        .filter(|i| *i < 64)
        .ok_or_else(|| anyhow::Error::from(wechat_error::codes::INVALID_MOMENTS_REQUEST))?;
    let thumb = q.variant == Some(MomentMediaVariant::Thumb);
    let media = app
        .core
        .moment_media(&a, &id, index, thumb)
        .await
        .map_err(logged("media"))?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-store".into()),
            ("etag", format!("\"{}\"", media.sha256)),
        ],
        media.bytes,
    )
        .into_response())
}

async fn like(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    Ok(Json(
        app.core
            .like_moment(&a, &id)
            .await
            .map_err(logged("like"))?,
    ))
}

async fn unlike(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    Ok(Json(
        app.core
            .unlike_moment(&a, &id)
            .await
            .map_err(logged("unlike"))?,
    ))
}

async fn comment(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(body): Json<wechat_core::MomentCommentInput>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    Ok(Json(
        app.core
            .comment_moment(&a, &id, body)
            .await
            .map_err(logged("comment"))?,
    ))
}

async fn delete_comment(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, comment_id)): Path<(String, String, String)>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    let comment_id: i32 = comment_id
        .parse()
        .ok()
        .filter(|&cid| cid != 0)
        .ok_or_else(|| anyhow::Error::from(wechat_error::codes::INVALID_MOMENTS_REQUEST))?;
    Ok(Json(
        app.core
            .delete_moment_comment(&a, &id, comment_id)
            .await
            .map_err(logged("delete-comment"))?,
    ))
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    c.require(Some(&a), "admin")?;
    app.core
        .delete_moment(&a, &id)
        .await
        .map_err(logged("delete"))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sync(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    body: Option<Json<wechat_core::MomentSyncInput>>,
) -> ApiResult<Json<wechat_core::MomentSyncPage>> {
    c.require(Some(&a), "read")?;
    let cursor = body.and_then(|Json(b)| b.cursor);
    Ok(Json(
        app.core
            .sync_moments(&a, cursor.as_deref())
            .await
            .map_err(logged("sync"))?,
    ))
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
