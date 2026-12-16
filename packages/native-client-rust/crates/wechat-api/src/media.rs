//! Bounded owned uploads and account-scoped media jobs and bytes.
use super::*;
use crate::actions::started;
use axum::extract::Multipart;
use wechat_core::{MediaSendRequest, MediaTransferRequest, MAX_SOURCE_BYTES};
use wechat_error::codes;

fn validate_upload_chunk(current: usize, next: usize) -> ApiResult<()> {
    if current
        .checked_add(next)
        .is_none_or(|n| n > MAX_SOURCE_BYTES)
    {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "upload_too_large",
        ));
    }
    Ok(())
}
/// One message from the request task: a body chunk, the end of the body
/// (`Ok(None)`), or why it stopped.
type UploadPiece = std::io::Result<Option<axum::body::Bytes>>;
/// Blocking reader over upload chunks sent from the request task, so the
/// encrypting writer consumes the body as it arrives. Only an explicit end
/// marker ends the body: a request dropped mid-upload closes the channel
/// without one and fails the upload instead of storing a truncated file.
struct ChunkReader {
    chunks: tokio::sync::mpsc::Receiver<UploadPiece>,
    current: axum::body::Bytes,
    ended: bool,
}
impl std::io::Read for ChunkReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.current.is_empty() {
            if self.ended {
                return Ok(0);
            }
            match self.chunks.blocking_recv() {
                Some(Ok(Some(chunk))) => self.current = chunk,
                Some(Ok(None)) => self.ended = true,
                Some(Err(error)) => return Err(error),
                None => return Err(std::io::Error::other("upload_interrupted")),
            }
        }
        let count = buffer.len().min(self.current.len());
        buffer[..count].copy_from_slice(&self.current[..count]);
        self.current = self.current.slice(count..);
        Ok(count)
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/uploads",
            post(upload).layer(DefaultBodyLimit::max(MAX_SOURCE_BYTES + 64 * 1024)),
        )
        .api_route(
            "/v1/accounts/{a}/uploads/{id}",
            axum::routing::delete(release_upload),
        )
        .api_route("/v1/accounts/{a}/messages/{id}/image", get(image))
        .api_route("/v1/accounts/{a}/messages/{id}/media", get(assets))
        .api_route(
            "/v1/accounts/{a}/media/lookup",
            post(assets_batch).layer(DefaultBodyLimit::max(384 * 1024)),
        )
        .api_route(
            "/v1/accounts/{a}/messages/{id}/media-transfers",
            post(transfer),
        )
        .api_route(
            "/v1/accounts/{a}/messages/{id}/items/{item}/media",
            get(item_assets),
        )
        .api_route(
            "/v1/accounts/{a}/messages/{id}/items/{item}/media-transfers",
            post(item_transfer),
        )
        .api_route("/v1/accounts/{a}/media/{id}", get(asset))
        .api_route("/v1/accounts/{a}/media/{id}/content", get(content))
        .api_route("/v1/accounts/{a}/media-jobs/{id}", get(job))
        .api_route("/v1/accounts/{a}/media-jobs/{id}/cancel", post(cancel_job))
        .api_route("/v1/accounts/{a}/media-jobs/{id}/retry", post(retry_job))
        .api_route(
            "/v1/accounts/{a}/media-jobs/{id}/retry-completed-upload",
            post(retry_completed_upload),
        )
        .api_route(
            "/v1/accounts/{a}/media-writeback/repair",
            post(repair_writeback),
        )
}
async fn repair_writeback(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<contracts::NativeMediaWritebackRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "media")?;
    if !(1..=100).contains(&input.limit) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_media_repair_limit",
        ));
    }
    started(app.core.media(&a).repair_writeback(input.limit)?)
}
async fn upload(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    mut form: Multipart,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let media = app.core.media(&a);
    media.check_account()?;
    let mut file: Option<wechat_store::OwnedMediaSource> = None;
    while let Some(mut field) = form
        .next_field()
        .await
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_upload"))?
    {
        if file.is_some() || field.name() != Some("file") {
            if let Some(stored) = file.take() {
                let _ = media.discard_upload(&stored.id).await;
            }
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_upload"));
        }
        let name = field.file_name().unwrap_or("attachment").to_owned();
        let mime = field
            .content_type()
            .unwrap_or("application/octet-stream")
            .to_owned();
        // The body is encrypted to disk as it arrives; it is never buffered whole.
        let (sender, chunks) = tokio::sync::mpsc::channel(4);
        let reader = ChunkReader {
            chunks,
            current: axum::body::Bytes::new(),
            ended: false,
        };
        let store = media.upload(&name, &mime, reader);
        let pump = async move {
            let mut total = 0usize;
            loop {
                match field.chunk().await {
                    Ok(Some(chunk)) => {
                        if let Err(error) = validate_upload_chunk(total, chunk.len()) {
                            let _ = sender
                                .send(Err(std::io::Error::other("upload_too_large")))
                                .await;
                            return Err(error);
                        }
                        total += chunk.len();
                        // A closed channel means the writer stopped; its error is reported.
                        if sender.send(Ok(Some(chunk))).await.is_err() {
                            return Ok(());
                        }
                    }
                    Ok(None) => {
                        let _ = sender.send(Ok(None)).await;
                        return Ok(());
                    }
                    Err(_) => {
                        let _ = sender
                            .send(Err(std::io::Error::other("upload_interrupted")))
                            .await;
                        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_upload"));
                    }
                }
            }
        };
        let (pumped, stored) = tokio::join!(pump, store);
        if let Err(error) = pumped {
            // The writer saw the failure too; never keep a stored body anyway.
            if let Ok(source) = stored {
                let _ = media.discard_upload(&source.id).await;
            }
            return Err(error);
        }
        file = Some(stored?);
    }
    let source = file.ok_or(ApiError::new(StatusCode::BAD_REQUEST, "file_required"))?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(source).map_err(anyhow::Error::from)?),
    ))
}
/// Delete an upload the caller has finished with, such as the source of a
/// sticker that has been added. Uploads a pending send or preparation still
/// needs are kept (409 `upload_in_use`).
async fn release_upload(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<crate::contracts::NativeUploadRelease>> {
    c.require(Some(&a), "send")?;
    let released = app.core.media(&a).release_upload(&id).await?;
    Ok(Json(crate::contracts::NativeUploadRelease { released }))
}
/// Options for fetching a saved image.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MediaQuery {
    /// `best` (the default), `original`, `standard` or `thumbnail`.
    quality: Option<String>,
}
async fn image(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let quality = match q.quality.as_deref().unwrap_or("best") {
        "best" => wechat_profile::ImageQuality::Best,
        "original" => wechat_profile::ImageQuality::Original,
        "standard" => wechat_profile::ImageQuality::Standard,
        "thumbnail" => wechat_profile::ImageQuality::Thumbnail,
        _ => return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_quality")),
    };
    let media = app
        .core
        .media(&a)
        .image(&id, quality)
        .await
        .map_err(ApiError::from)?;
    Ok((
        [
            ("content-type", media.media.media_type),
            ("cache-control", "private, no-store".into()),
            (
                "x-wechat-image-quality",
                serde_json::to_value(media.quality)
                    .map_err(anyhow::Error::from)?
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
            ),
        ],
        media.media.bytes,
    )
        .into_response())
}
async fn assets(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "media")?;
    let mut rows = app.core.media(&a).assets(vec![id]).await?;
    let assets = rows.pop().context(codes::MEDIA_RESULT_MISSING)?.1?;
    Ok(Json(json!({"items": assets})))
}

async fn assets_batch(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<contracts::NativeMediaBatchRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "media")?;
    if input.message_ids.is_empty()
        || input.message_ids.len() > 40
        || input
            .message_ids
            .iter()
            .any(|id| id.is_empty() || id.len() > 8192)
    {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    let rows = app.core.media(&a).assets(input.message_ids).await?;
    let items = rows
        .into_iter()
        .map(|(message_id, result)| match result {
            Ok(assets) => contracts::NativeMediaBatchItem {
                message_id,
                assets,
                error: None,
            },
            Err(error) => {
                let error = ApiError::from(error);
                contracts::NativeMediaBatchItem {
                    message_id,
                    assets: Vec::new(),
                    error: Some(error.code.into()),
                }
            }
        })
        .collect();
    Ok(Json(
        serde_json::to_value(contracts::NativeMediaBatch { items }).map_err(anyhow::Error::from)?,
    ))
}
async fn transfer(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<MediaTransferRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "media")?;
    if id != input.message_id {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "message_identity_mismatch",
        ));
    }
    let job = app.core.media(&a).transfer(input).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(job).map_err(anyhow::Error::from)?),
    ))
}
/// The attachments of one item inside a forwarded chat history.
async fn item_assets(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, item)): Path<(String, String, String)>,
) -> ApiResult<Json<contracts::NativeMediaAssets>> {
    c.require(Some(&a), "media")?;
    let items = app.core.media(&a).item_assets(&id, &item).await?;
    Ok(Json(contracts::NativeMediaAssets { items }))
}
async fn item_transfer(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, item)): Path<(String, String, String)>,
    Json(input): Json<MediaTransferRequest>,
) -> ApiResult<(StatusCode, Json<wechat_core::media_types::MediaJob>)> {
    c.require(Some(&a), "media")?;
    if id != input.message_id {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "message_identity_mismatch",
        ));
    }
    let job = app.core.media(&a).item_transfer(&item, input).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}
async fn asset(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "media")?;
    Ok(Json(
        serde_json::to_value(
            app.core
                .media(&a)
                .asset(&id)
                .await
                .map_err(ApiError::from)?,
        )
        .map_err(anyhow::Error::from)?,
    ))
}
async fn job(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::media_types::MediaJob>> {
    c.require(Some(&a), "media")
        .or_else(|_| c.require(Some(&a), "send"))?;
    let media = app.core.media(&a);
    let job = media.job(&id)?;
    c.require(Some(&a), job.scope())?;
    Ok(Json(job))
}
async fn cancel_job(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::media_types::MediaJob>> {
    c.require(Some(&a), "media")
        .or_else(|_| c.require(Some(&a), "send"))?;
    let media = app.core.media(&a);
    let job = media.job(&id)?;
    c.require(Some(&a), job.scope())?;
    Ok(Json(media.cancel_job(&id)?))
}
async fn retry_job(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    request: Option<Json<contracts::NativeMediaJobRetryRequest>>,
) -> ApiResult<(StatusCode, Json<wechat_core::media_types::MediaJob>)> {
    c.require(Some(&a), "media")
        .or_else(|_| c.require(Some(&a), "send"))?;
    let media = app.core.media(&a);
    let job = media.job(&id)?;
    c.require(Some(&a), job.scope())?;
    let reuse = request
        .and_then(|Json(request)| request.reuse_completed_upload)
        .unwrap_or(false);
    if reuse {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "completed_upload_retry_route_required",
        ));
    }
    Ok((StatusCode::ACCEPTED, Json(media.retry_job(&id)?)))
}
async fn retry_completed_upload(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(request): Json<contracts::NativeMediaJobRetryRequest>,
) -> ApiResult<(StatusCode, Json<wechat_core::media_types::MediaJob>)> {
    c.require(Some(&a), "send")?;
    if request.reuse_completed_upload != Some(true) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "completed_upload_retry_opt_in_required",
        ));
    }
    let retried = app.core.media(&a).retry_completed_upload(&id).await?;
    Ok((StatusCode::ACCEPTED, Json(retried)))
}
async fn content(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    method: axum::http::Method,
    Path((a, id)): Path<(String, String)>,
    Query(query): Query<ContentQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let _ = &query.ticket;
    if let Some(filename) = query.filename.as_deref() {
        crate::media_tickets::validate_download_filename(filename)?;
    }
    let prefix = format!("media-{id}");
    if matches!(query.representation, ContentRepresentation::Preview) {
        // A still preview is decoded when asked for and is small.
        let (media, timing) = app
            .core
            .media(&a)
            .preview(&id)
            .await
            .map_err(ApiError::from)?;
        let disposition = crate::media_tickets::download_disposition(
            query.download,
            query.filename.as_deref(),
            &prefix,
            &media.content_type,
        )?;
        return Ok(timed_response(
            content_response(media, &headers, disposition.as_deref())?,
            timing,
        ));
    }
    let range_request = crate::moments::media_range_request(&method, &headers);
    if let Some(stream) = app
        .core
        .media(&a)
        .try_stream_video(&id, range_request)
        .await
        .map_err(ApiError::from)?
    {
        let moment_query = crate::moments::MomentMediaQuery {
            variant: None,
            ticket: query.ticket.clone(),
            download: query.download,
            filename: query.filename.clone(),
        };
        return crate::moments::media_stream_response(
            stream,
            &headers,
            method == axum::http::Method::HEAD,
            &moment_query,
            &prefix,
        );
    }
    let head_only = method == axum::http::Method::HEAD;
    let wanted = ContentRequest::new(&headers);
    let (media, timing) = app
        .core
        .media(&a)
        .content(&id, move |total, sha256| wanted.range(total, sha256))
        .await
        .map_err(ApiError::from)?;
    let disposition = crate::media_tickets::download_disposition(
        query.download,
        query.filename.as_deref(),
        &prefix,
        &media.content_type,
    )?;
    Ok(timed_response(
        stream_response(media, &headers, head_only, disposition.as_deref())?,
        timing,
    ))
}
/// The conditional and range headers of a content request, kept so the range
/// can be chosen once the attachment's length and digest are known.
struct ContentRequest {
    range: Option<String>,
    if_range: Option<String>,
    if_none_match: Option<String>,
}
impl ContentRequest {
    fn new(headers: &HeaderMap) -> Self {
        let text = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        Self {
            range: text("range"),
            if_range: text("if-range"),
            if_none_match: text("if-none-match"),
        }
    }
    /// The inclusive byte range to read, or `None` for the whole attachment.
    /// Nothing is read for a request answered with 304 or 416.
    fn range(&self, total: u64, sha256: &str) -> Option<(u64, u64)> {
        let etag = format!("\"{sha256}\"");
        if self
            .if_none_match
            .as_deref()
            .is_some_and(|v| wechat_core::etag_matches(v, &etag))
        {
            return None;
        }
        if self
            .if_range
            .as_deref()
            .is_some_and(|value| value.trim() != etag)
        {
            return None;
        }
        wechat_core::parse_byte_range_u64(self.range.as_deref()?, total)
    }
}
/// A content response whose body is read from `media` as it is sent. Headers
/// and status codes are the same as for a response built from bytes.
fn stream_response(
    media: wechat_core::media_types::MediaContentStream,
    headers: &HeaderMap,
    head_only: bool,
    disposition: Option<&str>,
) -> ApiResult<Response> {
    let total = media.byte_length;
    let etag = format!("\"{}\"", media.sha256);
    let response = Response::builder()
        .header("cache-control", "private, no-store")
        .header("accept-ranges", "bytes")
        .header("etag", &etag);
    if headers
        .get("if-none-match")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| wechat_core::etag_matches(v, &etag))
    {
        return Ok(response
            .status(StatusCode::NOT_MODIFIED)
            .body(axum::body::Body::empty())
            .expect("valid media response"));
    }
    let requested = headers.get("range").is_some()
        && headers
            .get("if-range")
            .and_then(|v| v.to_str().ok())
            .is_none_or(|v| v.trim() == etag);
    let (status, length, mut response) = match media.range {
        Some((start, end)) => (
            StatusCode::PARTIAL_CONTENT,
            end - start + 1,
            response.header("content-range", format!("bytes {start}-{end}/{total}")),
        ),
        None if requested => {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("content-range", format!("bytes */{total}"))
                .body(axum::body::Body::empty())
                .expect("valid range response"));
        }
        None => (StatusCode::OK, total, response),
    };
    if let Some(disposition) = disposition {
        response = response
            .header("x-content-type-options", "nosniff")
            .header("content-disposition", disposition);
    }
    let body = if head_only {
        axum::body::Body::empty()
    } else {
        streaming_body(media.body)
    };
    // MIME is validated when bytes are cached, and never taken from a URL.
    response
        .header("content-type", media.content_type)
        .header("content-length", length)
        .status(status)
        .body(body)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response"))
}
/// A response body read from `body` on a blocking thread, at most a few steps
/// ahead of the client. A read error ends the body with an error, which cuts
/// the connection, so a client never gets a complete response with bytes that
/// failed a check.
pub(super) fn streaming_body(mut body: Box<dyn std::io::Read + Send>) -> axum::body::Body {
    const STEP: usize = 256 * 1024;
    let (sender, mut receiver) =
        tokio::sync::mpsc::channel::<std::io::Result<axum::body::Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let mut buffer = vec![0u8; STEP];
        loop {
            let piece = match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => Ok(axum::body::Bytes::copy_from_slice(&buffer[..read])),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => Err(error),
            };
            let failed = piece.is_err();
            // A closed channel means the client went away.
            if sender.blocking_send(piece).is_err() || failed {
                break;
            }
        }
    });
    axum::body::Body::from_stream(async_stream::stream! {
        while let Some(piece) = receiver.recv().await {
            yield piece;
        }
    })
}
fn content_response(
    media: wechat_core::media_types::MediaContent,
    headers: &HeaderMap,
    disposition: Option<&str>,
) -> ApiResult<Response> {
    let bytes = axum::body::Bytes::from(media.bytes);
    let total = bytes.len();
    let etag = format!("\"{}\"", media.sha256);
    let mut response = Response::builder()
        .header("cache-control", "private, no-store")
        .header("accept-ranges", "bytes")
        .header("etag", &etag);
    if let Some(source_sha256) = media.source_sha256 {
        response = response.header("x-source-sha256", source_sha256);
    }
    if headers
        .get("if-none-match")
        .is_some_and(|v| v.as_bytes() == etag.as_bytes())
    {
        return Ok(response
            .status(StatusCode::NOT_MODIFIED)
            .body(axum::body::Body::empty())
            .expect("valid media response"));
    }
    let range = headers.get("range").filter(|_| {
        headers
            .get("if-range")
            .is_none_or(|v| v.as_bytes() == etag.as_bytes())
    });
    let (status, body) = if let Some(value) = range {
        let selected = value
            .to_str()
            .ok()
            .and_then(|r| wechat_core::parse_byte_range_u64(r, total as u64));
        let Some((start, end)) = selected else {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("content-range", format!("bytes */{total}"))
                .body(axum::body::Body::empty())
                .expect("valid range response"));
        };
        response = response.header("content-range", format!("bytes {start}-{end}/{total}"));
        (
            StatusCode::PARTIAL_CONTENT,
            bytes.slice(start as usize..=end as usize),
        )
    } else {
        (StatusCode::OK, bytes)
    };
    if let Some(disposition) = disposition {
        response = response
            .header("x-content-type-options", "nosniff")
            .header("content-disposition", disposition);
    }
    // MIME is validated when bytes are cached, and never taken from a URL.
    response = response
        .header("content-type", media.content_type)
        .header("content-length", body.len());
    response
        .status(status)
        .body(axum::body::Body::from(body))
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "invalid_media_response"))
}
/// Which bytes of a media asset to return.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    ts_rs::TS,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ContentRepresentation {
    /// The file itself.
    #[default]
    Original,
    /// The saved preview of the file.
    Preview,
}
/// Options for fetching media bytes.
#[derive(Deserialize, Default, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ContentQuery {
    /// The file itself or its preview. Defaults to the original.
    #[serde(default)]
    representation: ContentRepresentation,
    /// Short-lived multi-use stream ticket from `POST /v1/accounts/{a}/media-tickets`
    /// for callers that cannot send an `Authorization` header.
    #[serde(default)]
    ticket: Option<String>,
    /// When true or `1`, respond with `Content-Disposition: attachment` for saving to disk.
    #[serde(
        default,
        deserialize_with = "crate::media_tickets::deserialize_optional_query_bool"
    )]
    download: Option<bool>,
    /// Optional safe attachment basename used when `download` is enabled.
    #[serde(default)]
    filename: Option<String>,
}
pub(super) async fn send(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = super::idempotency_key(&headers)?;
    if input.get("quote").is_some() && input.get("kind").is_some_and(|v| v != "text") {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"));
    }
    if input.get("kind").is_some_and(|v| v == "contact_card") {
        let request: wechat_core::ContactCardSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        request
            .validate()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_contact_card_request"))?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(
                serde_json::to_value(app.core.send_contact_card(&a, key, request).await?)
                    .map_err(anyhow::Error::from)?,
            ),
        ));
    }
    if input
        .get("kind")
        .is_some_and(|v| v == "share" || v == "music")
    {
        let request: wechat_core::ShareSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        request
            .validate()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_share_request"))?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(
                serde_json::to_value(app.core.send_share(&a, key, request).await?)
                    .map_err(anyhow::Error::from)?,
            ),
        ));
    }
    if input.get("kind").is_some_and(|v| v == "group_note") {
        let request: wechat_core::GroupNoteSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        // Joining reads the note's newest copy from the profile.
        c.require(Some(&a), "read")?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(
                serde_json::to_value(app.core.send_group_note(&a, key, request).await?)
                    .map_err(anyhow::Error::from)?,
            ),
        ));
    }
    if input.get("kind").is_some_and(|v| v == "pat") {
        let request: wechat_core::PatSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        request
            .validate()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_pat_request"))?;
        let intent = app.core.send_pat(&a, key, request).await?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(serde_json::to_value(intent).map_err(anyhow::Error::from)?),
        ));
    }
    if input.get("kind").is_some_and(|v| v == "sticker") {
        let request: wechat_core::StickerSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        let job = app.core.stickers(&a)?.send(key, request).await?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(serde_json::to_value(job).map_err(anyhow::Error::from)?),
        ));
    }
    if input.get("kind").is_some_and(|v| v == "media_batch") {
        let request: wechat_core::MediaBatchSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        let (core, key) = (app.core.clone(), key.to_owned());
        let job = super::work(move || core.send_media_batch(&a, &key, request)).await?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(serde_json::to_value(job).map_err(anyhow::Error::from)?),
        ));
    }
    if input.get("kind").is_some_and(|v| v != "text") {
        let request: MediaSendRequest = serde_json::from_value(input)
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
        return Ok((
            StatusCode::ACCEPTED,
            Json(
                serde_json::to_value(app.core.send_media(&a, key, request)?)
                    .map_err(anyhow::Error::from)?,
            ),
        ));
    }
    let mut input = input;
    if let Some(object) = input.as_object_mut() {
        object.remove("kind");
    }
    let request: TextSend = serde_json::from_value(input)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
    if let Some(mentions) = &request.mentions {
        mentions
            .validate()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_mentions"))?;
        if !request.thread_id.ends_with("@chatroom") {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "mentions_require_group",
            ));
        }
    }
    let send = if let Some(reference) = request.quote {
        c.require(Some(&a), "read")?;
        app.core
            .send_quoted_text_with_mentions(
                &a,
                key,
                &request.thread_id,
                &request.text,
                reference,
                request.mentions,
            )
            .await?
    } else if let Some(mentions) = request.mentions {
        app.core
            .send_mentioned_text(&a, key, &request.thread_id, &request.text, mentions)
            .await?
    } else {
        app.core
            .send_text(&a, key, &request.thread_id, &request.text)
            .await?
    };
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(send).map_err(anyhow::Error::from)?),
    ))
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "video_stream_route_tests.rs"]
mod video_stream_route_tests;
