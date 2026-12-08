//! Moments: the feed or one person's album, one post, a post's photo or video
//! content, publishing a post and deleting this account's own post. `lib.rs`
//! registers these routes.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/moments", get(list).post(create))
        .api_route("/v1/accounts/{a}/moments/{id}", get(moment).delete(remove))
        .api_route(
            "/v1/accounts/{a}/moments/{id}/media/{index}/content",
            get(content),
        )
}

/// TypeScript declarations of the Moments payloads, which `contracts::typescript`
/// appends after its own.
pub(crate) fn declarations() -> [String; 21] {
    use ts_rs::TS;
    [
        wechat_core::MomentPostRequest::decl(),
        wechat_core::MomentContent::decl(),
        wechat_core::MomentVisibility::decl(),
        wechat_core::MomentDeletion::decl(),
        wechat_store::MomentPostJob::decl(),
        wechat_store::MomentPostState::decl(),
        wechat_store::MomentPostResult::decl(),
        wechat_store::MomentPostPhase::decl(),
        wechat_store::MomentPostOutcome::decl(),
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

async fn create(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::MomentPostRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let job = app
        .core
        .post_moment(&a, key, input)
        .await
        .map_err(logged("post"))?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<wechat_store::MomentPostJob>(
            serde_json::to_value(job).map_err(anyhow::Error::from)?,
        )?,
    ))
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "send")?;
    let deleted = app
        .core
        .delete_moment(&a, &id)
        .await
        .map_err(logged("delete"))?;
    checked::<wechat_core::MomentDeletion>(
        serde_json::to_value(deleted).map_err(anyhow::Error::from)?,
    )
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

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;
