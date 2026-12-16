//! Ephemeral multi-select message download routes (preview, prepare, poll, stream, cancel).
use super::*;
use wechat_core::DownloadError;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/downloads/preview", post(preview_download))
        .api_route("/v1/accounts/{a}/downloads", post(create_download))
        .api_route(
            "/v1/accounts/{a}/downloads/{id}",
            get(get_download).delete(cancel_download),
        )
        .api_route(
            "/v1/accounts/{a}/downloads/{id}/content",
            get(download_content),
        )
}

fn map_download_error(error: DownloadError) -> ApiError {
    let status = match error {
        DownloadError::MediaScopeRequired => StatusCode::FORBIDDEN,
        DownloadError::InvalidRequest
        | DownloadError::SourceThreadMismatch
        | DownloadError::UnsupportedMessage => StatusCode::BAD_REQUEST,
        DownloadError::AccountNotFound
        | DownloadError::MessageNotFound
        | DownloadError::NotFound => StatusCode::NOT_FOUND,
        DownloadError::MessageRecalled
        | DownloadError::NotReady
        | DownloadError::AccountDisconnected
        | DownloadError::IntegrityFailed => StatusCode::CONFLICT,
        DownloadError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(status, error.code())
}

async fn run_download<T: Send + 'static>(
    f: impl FnOnce() -> std::result::Result<T, DownloadError> + Send + 'static,
) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "worker_failed"))?
        .map_err(map_download_error)
}

fn encode_rfc5987(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let safe = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if safe {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(crate) fn content_disposition_header(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii.is_empty() {
        "download".to_owned()
    } else {
        ascii
    };
    let encoded = encode_rfc5987(filename);
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

async fn preview_download(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<wechat_core::MessageDownloadRequest>,
) -> ApiResult<Json<wechat_core::MessageDownloadPreview>> {
    c.require(Some(&a), "read")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let core = app.core.clone();
    let preview =
        run_download(move || core.preview_message_download_with_scope(&a, &input, allow_media))
            .await?;
    Ok(Json(preview))
}

async fn create_download(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<wechat_core::MessageDownloadRequest>,
) -> ApiResult<(StatusCode, Json<wechat_core::MessageDownload>)> {
    c.require(Some(&a), "read")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let download = app
        .core
        .create_message_download_with_scope(&a, input, allow_media)
        .await
        .map_err(map_download_error)?;
    Ok((StatusCode::ACCEPTED, Json(download)))
}

async fn get_download(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageDownload>> {
    c.require(Some(&a), "read")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let core = app.core.clone();
    let download =
        run_download(move || core.message_download_with_scope(&a, &id, allow_media)).await?;
    Ok(Json(download))
}

async fn cancel_download(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageDownload>> {
    c.require(Some(&a), "read")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let core = app.core.clone();
    let download =
        run_download(move || core.cancel_message_download_with_scope(&a, &id, allow_media)).await?;
    Ok(Json(download))
}

async fn download_content(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "read")?;
    let allow_media = c.require(Some(&a), "media").is_ok();
    let core = app.core.clone();
    let content =
        run_download(move || core.open_message_download_content_with_scope(&a, &id, allow_media))
            .await?;
    let disposition = content_disposition_header(&content.filename);
    Response::builder()
        .status(StatusCode::OK)
        .header("cache-control", "private, no-store")
        .header("x-content-type-options", "nosniff")
        .header("content-type", content.content_type)
        .header("content-length", content.byte_length)
        .header("content-disposition", disposition)
        .body(media::streaming_body(content.body))
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "invalid_download_response",
            )
        })
}

#[cfg(test)]
#[path = "downloads_tests.rs"]
mod tests;
