//! Moments: the feed or one person's album, one post, a post's photo or
//! video content, the notices the Moments sync stored, liking, commenting,
//! unliking and deleting a comment, and publishing a post and pinning or
//! deleting this account's own post. `lib.rs` registers these routes.
use super::*;
use axum::routing::{delete, put};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/moments", get(list).post(create))
        .api_route("/v1/accounts/{a}/moments/status", get(status))
        .api_route("/v1/accounts/{a}/moments/read", post(read_feed))
        .api_route(
            "/v1/accounts/{a}/moments/{id}",
            get(moment).patch(update).delete(remove),
        )
        .api_route(
            "/v1/accounts/{a}/moments/{id}/media/{index}/content",
            get(content),
        )
        .api_route("/v1/accounts/{a}/moment-notices", get(notices))
        .api_route("/v1/accounts/{a}/moment-notices/read", post(read_notices))
        .api_route(
            "/v1/accounts/{a}/moments/{id}/like",
            put(like).delete(unlike),
        )
        .api_route("/v1/accounts/{a}/moments/{id}/comments", post(comment))
        .api_route(
            "/v1/accounts/{a}/moments/{id}/comments/{comment}",
            delete(uncomment),
        )
}

/// TypeScript declarations of the Moments payloads, which `contracts::typescript`
/// appends after its own.
pub(crate) fn declarations() -> [String; 43] {
    use ts_rs::TS;
    [
        wechat_core::MomentPostRequest::decl(),
        wechat_core::MomentContent::decl(),
        wechat_core::MomentCover::decl(),
        wechat_core::MomentPhotoSet::decl(),
        wechat_core::MomentChannelsMedia::decl(),
        wechat_core::MomentNoteItem::decl(),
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
        wechat_core::MomentNotice::decl(),
        wechat_core::MomentNoticeKind::decl(),
        wechat_core::MomentNoticeReplyTo::decl(),
        wechat_core::MomentNoticePage::decl(),
        wechat_core::MomentNoticeRemoved::decl(),
        wechat_core::MomentNoticeReadSyncState::decl(),
        wechat_core::MomentNoticesRead::decl(),
        wechat_core::MomentFeedIndicator::decl(),
        wechat_core::MomentsStatus::decl(),
        wechat_core::MomentFeedReadSyncState::decl(),
        wechat_core::MomentFeedRead::decl(),
        wechat_core::MomentCommentResult::decl(),
        wechat_core::MomentCommentOutcome::decl(),
        MomentNoticesQuery::decl(),
        MomentFeedReadRequest::decl(),
        MomentCommentBody::decl(),
        MomentUpdate::decl(),
        MomentCommentOperation::decl(),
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
    /// first page is always read from WeChat. Cannot be combined with `search`.
    #[ts(optional)]
    refresh: Option<bool>,
    /// List only the posts `author` pinned to the top of their album, newest
    /// first. The first page is read from WeChat. Needs `author` and cannot be
    /// combined with `search`.
    #[ts(optional)]
    pinned: Option<bool>,
    /// Search saved Moments locally in `sns.db` without contacting WeChat (up
    /// to 256 bytes; whitespace-separated terms must all match). Cannot be
    /// combined with `refresh` or `pinned`. The name `query` is accepted too.
    #[serde(alias = "query")]
    #[ts(optional)]
    search: Option<String>,
}

/// How to read one post.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentQuery {
    /// Read the post from WeChat again even when it is stored.
    #[ts(optional)]
    refresh: Option<bool>,
}

/// A change to one of this account's own posts.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentUpdate {
    /// True to pin the post to the top of this account's album, false to take
    /// its pin away.
    pinned: bool,
}

/// Which file of a post's photo or video, or a Channels favorite's cover or video.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentMediaQuery {
    /// `thumb` for the thumbnail (a video's cover), `full` for the photo or video (default).
    #[ts(optional)]
    pub(crate) variant: Option<MomentMediaVariant>,
    /// Short-lived multi-use stream ticket from `POST /v1/accounts/{a}/media-tickets`
    /// for callers that cannot send an `Authorization` header.
    #[serde(default)]
    #[ts(optional)]
    pub(crate) ticket: Option<String>,
    /// When true or `1`, respond with `Content-Disposition: attachment` for saving to disk.
    #[serde(
        default,
        deserialize_with = "crate::media_tickets::deserialize_optional_query_bool"
    )]
    #[ts(optional)]
    pub(crate) download: Option<bool>,
    /// Optional safe attachment basename used when `download` is enabled.
    #[serde(default)]
    #[ts(optional)]
    pub(crate) filename: Option<String>,
}

/// A post media file.
#[derive(
    Clone, Copy, Debug, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema, PartialEq, Eq,
)]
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
        .with_refresh(q.refresh.unwrap_or(false))
        .with_pinned(q.pinned.unwrap_or(false))?
        .with_search(q.search.as_deref())?;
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
    // A key is optional: without one each request is its own post job.
    let key = if headers.contains_key("idempotency-key") {
        Some(idempotency_key(&headers)?)
    } else {
        None
    };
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

async fn update(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(body): Json<MomentUpdate>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    Ok(Json(
        app.core
            .pin_moment(&a, &id, body.pinned)
            .await
            .map_err(logged("pin"))?,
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
    method: axum::http::Method,
    headers: HeaderMap,
    Path((a, id, index)): Path<(String, String, String)>,
    Query(q): Query<MomentMediaQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let _ = &q.ticket;
    if let Some(filename) = q.filename.as_deref() {
        crate::media_tickets::validate_download_filename(filename)?;
    }
    let index: usize = index
        .parse()
        .ok()
        .filter(|i| *i < 64)
        .ok_or_else(|| anyhow::Error::from(wechat_error::codes::INVALID_MOMENTS_REQUEST))?;
    let thumb = q.variant == Some(MomentMediaVariant::Thumb);
    let range_request = media_range_request(&method, &headers);
    let stream = app
        .core
        .moment_media_stream(&a, &id, index, thumb, range_request)
        .await
        .map_err(logged("media"))?;
    let prefix = format!("moment-{id}-{index}");
    media_stream_response(
        stream,
        &headers,
        method == axum::http::Method::HEAD,
        &q,
        &prefix,
    )
}

pub(crate) fn media_range_request(
    method: &axum::http::Method,
    headers: &HeaderMap,
) -> wechat_core::MomentMediaRangeRequest {
    let header_str = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    wechat_core::MomentMediaRangeRequest {
        range: header_str("range"),
        if_range: header_str("if-range"),
        if_none_match: header_str("if-none-match"),
        head_only: *method == axum::http::Method::HEAD,
    }
}

pub(crate) fn media_stream_response(
    stream: wechat_core::MomentMediaStream,
    headers: &HeaderMap,
    head_only: bool,
    q: &MomentMediaQuery,
    prefix: &str,
) -> ApiResult<Response> {
    match stream {
        wechat_core::MomentMediaStream::Bytes(media) => {
            let disposition = crate::media_tickets::download_disposition(
                q.download,
                q.filename.as_deref(),
                prefix,
                &media.media_type,
            )?;
            moment_bytes_response(media, headers, head_only, disposition.as_deref())
        }
        wechat_core::MomentMediaStream::Stream(body) => {
            let disposition = crate::media_tickets::download_disposition(
                q.download,
                q.filename.as_deref(),
                prefix,
                &body.content_type,
            )?;
            moment_stream_response(body, head_only, disposition.as_deref())
        }
        wechat_core::MomentMediaStream::NotModified { etag } => Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header("cache-control", "private, no-store")
            .header("accept-ranges", "bytes")
            .header("etag", etag)
            .body(axum::body::Body::empty())
            .map_err(|_| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response")
            }),
        wechat_core::MomentMediaStream::RangeNotSatisfiable { total_bytes, etag } => {
            Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("cache-control", "private, no-store")
                .header("accept-ranges", "bytes")
                .header("etag", etag)
                .header("content-range", format!("bytes */{total_bytes}"))
                .body(axum::body::Body::empty())
                .map_err(|_| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response")
                })
        }
    }
}

fn moment_bytes_response(
    media: wechat_profile::CachedBytes,
    headers: &HeaderMap,
    head_only: bool,
    disposition: Option<&str>,
) -> ApiResult<Response> {
    let bytes = axum::body::Bytes::from(media.bytes);
    let total = bytes.len();
    let etag = format!("\"{}\"", media.sha256);
    let mut response = Response::builder()
        .header("cache-control", "private, no-store")
        .header("accept-ranges", "bytes")
        .header("etag", &etag);
    if headers
        .get("if-none-match")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| wechat_core::etag_matches(v, &etag))
    {
        return response
            .status(StatusCode::NOT_MODIFIED)
            .body(axum::body::Body::empty())
            .map_err(|_| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response")
            });
    }
    let range = headers.get("range").filter(|_| {
        headers
            .get("if-range")
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| v.trim() == etag)
    });
    let (status, len, body) = if let Some(value) = range {
        let selected = value
            .to_str()
            .ok()
            .and_then(|r| wechat_core::parse_byte_range_u64(r, total as u64));
        let Some((start, end)) = selected else {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("content-range", format!("bytes */{total}"))
                .body(axum::body::Body::empty())
                .map_err(|_| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response")
                });
        };
        response = response.header("content-range", format!("bytes {start}-{end}/{total}"));
        let slice_len = (end - start + 1) as usize;
        let payload = if head_only {
            axum::body::Body::empty()
        } else {
            axum::body::Body::from(bytes.slice(start as usize..=end as usize))
        };
        (StatusCode::PARTIAL_CONTENT, slice_len, payload)
    } else {
        let payload = if head_only {
            axum::body::Body::empty()
        } else {
            axum::body::Body::from(bytes)
        };
        (StatusCode::OK, total, payload)
    };
    if let Some(disposition) = disposition {
        response = response
            .header("x-content-type-options", "nosniff")
            .header("content-disposition", disposition);
    }
    response
        .header("content-type", media.media_type)
        .header("content-length", len)
        .status(status)
        .body(body)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response"))
}

fn moment_stream_response(
    stream: wechat_core::MomentStreamBody,
    head_only: bool,
    disposition: Option<&str>,
) -> ApiResult<Response> {
    let mut response = Response::builder()
        .header("cache-control", "private, no-store")
        .header("accept-ranges", "bytes")
        .header("etag", stream.etag)
        .header("content-type", stream.content_type);
    let status = match stream.range {
        Some((start, end)) => {
            let slice_len = end
                .checked_sub(start)
                .and_then(|d| d.checked_add(1))
                .ok_or(ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "invalid_media_response",
                ))?;
            let total = stream
                .byte_length
                .map_or_else(|| "*".to_owned(), |n| n.to_string());
            response = response
                .header("content-range", format!("bytes {start}-{end}/{total}"))
                .header("content-length", slice_len);
            StatusCode::PARTIAL_CONTENT
        }
        None => {
            if let Some(total) = stream.byte_length {
                response = response.header("content-length", total);
            }
            StatusCode::OK
        }
    };
    if let Some(disposition) = disposition {
        response = response
            .header("x-content-type-options", "nosniff")
            .header("content-disposition", disposition);
    }
    let body = if head_only {
        axum::body::Body::empty()
    } else {
        let mut rx = stream.rx;
        axum::body::Body::from_stream(async_stream::stream! {
            while let Some(piece) = rx.recv().await {
                yield piece.map(axum::body::Bytes::from);
            }
        })
    };
    response
        .status(status)
        .body(body)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response"))
}

/// Which page of Moments notices to list.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentNoticesQuery {
    /// Continue below this notice ID: the previous page's `next`.
    #[ts(optional)]
    before: Option<String>,
    /// Return at most this many notices, 1 to 100 (default 20).
    #[ts(optional)]
    limit: Option<usize>,
    /// Only unread notices.
    #[ts(optional)]
    unread: Option<bool>,
}

/// A comment to post on a Moments post.
#[derive(Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentCommentBody {
    /// Comment text.
    text: String,
    /// Reply to this comment of the post, by the ID the post's comments give
    /// it. Replying to the comment of someone who is not a friend is refused.
    #[ts(optional)]
    reply_to: Option<String>,
}

/// A `moment_comment` operation: an account operation whose `result` is a
/// `MomentCommentResult`.
#[derive(Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MomentCommentOperation {
    /// Operation ID, to look the operation up under `/account-operations`.
    id: String,
    /// ID of the account the operation belongs to.
    account_id: String,
    /// Always `moment_comment`.
    kind: String,
    /// `queued`, `running`, `succeeded`, `failed`, `needs_review` (WeChat may
    /// have the comment; it is never sent again) or `expired`.
    state: String,
    /// The comment's progress.
    result: wechat_core::MomentCommentResult,
    /// When the operation was created, as an RFC 3339 time.
    created_at: String,
    /// When the operation last changed, as an RFC 3339 time.
    updated_at: String,
}

/// Optional body for marking the Moments feed indicator read
/// (`POST /v1/accounts/{a}/moments/read`).
#[derive(Default, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MomentFeedReadRequest {
    /// Positive read-through cutoff in Unix seconds (`1..=2147483646`),
    /// clamped locally to the stored feed indicator's post timestamp so a fast
    /// client clock cannot hide later posts; omit to mark up to the latest
    /// observed friend post time.
    #[serde(default)]
    #[ts(optional)]
    up_to: Option<u32>,
}

impl MomentFeedReadRequest {
    fn from_body(body: &[u8]) -> std::result::Result<Self, serde_json::Error> {
        if body.is_empty() {
            Ok(Self::default())
        } else {
            serde_json::from_slice(body)
        }
    }
}

async fn status(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<wechat_core::MomentsStatus>> {
    c.require(Some(&a), "read")?;
    Ok(Json(
        app.core
            .moments_status(&a)
            .await
            .map_err(logged("status"))?,
    ))
}

async fn read_feed(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<wechat_core::MomentFeedRead>> {
    c.require(Some(&a), "read-state")?;
    let input = MomentFeedReadRequest::from_body(&body)
        .map_err(|_| anyhow::Error::from(wechat_error::codes::INVALID_MOMENTS_REQUEST))?;
    if input
        .up_to
        .is_some_and(|cutoff| cutoff == 0 || cutoff > wechat_core::MAX_MOMENT_FEED_READ_UP_TO)
    {
        return Err(anyhow::Error::from(wechat_error::codes::INVALID_MOMENTS_REQUEST).into());
    }
    Ok(Json(
        app.core
            .mark_moments_read(&a, input.up_to)
            .await
            .map_err(logged("feed read"))?,
    ))
}

async fn notices(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<MomentNoticesQuery>,
) -> ApiResult<Json<wechat_core::MomentNoticePage>> {
    c.require(Some(&a), "read")?;
    let query =
        wechat_core::MomentNoticeQuery::new(q.before.as_deref(), q.limit, q.unread == Some(true))?;
    Ok(Json(
        app.core
            .moment_notices(&a, query)
            .await
            .map_err(logged("notices"))?,
    ))
}

async fn read_notices(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<wechat_core::MomentNoticesRead>> {
    c.require(Some(&a), "read-state")?;
    Ok(Json(
        app.core
            .mark_moment_notices_read(&a)
            .await
            .map_err(logged("notices read"))?,
    ))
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
    headers: HeaderMap,
    Json(body): Json<MomentCommentBody>,
) -> ApiResult<(StatusCode, Json<MomentCommentOperation>)> {
    c.require(Some(&a), "send")?;
    // A key is optional: without one each request is its own comment.
    let key = if headers.contains_key("idempotency-key") {
        Some(idempotency_key(&headers)?)
    } else {
        None
    };
    let input = wechat_core::MomentCommentInput {
        text: body.text,
        reply_to: body.reply_to,
    };
    let op = app
        .core
        .comment_moment(&a, &id, input, key)
        .await
        .map_err(logged("comment"))?;
    let op = serde_json::from_value(serde_json::to_value(op).map_err(anyhow::Error::from)?)
        .map_err(anyhow::Error::from)?;
    Ok((StatusCode::ACCEPTED, Json(op)))
}

async fn uncomment(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, comment)): Path<(String, String, String)>,
) -> ApiResult<Json<wechat_core::Moment>> {
    c.require(Some(&a), "send")?;
    Ok(Json(
        app.core
            .delete_moment_comment(&a, &id, &comment)
            .await
            .map_err(logged("comment deletion"))?,
    ))
}

#[cfg(test)]
#[path = "moments_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "channels_stream_tests.rs"]
mod channels_stream_tests;
