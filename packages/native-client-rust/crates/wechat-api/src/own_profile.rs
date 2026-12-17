//! Logged-in account personal profile: reading and editing profile fields,
//! reading and uploading own avatar and Moments cover images, and fetching or
//! resetting the account's own QR code.
//!
//! Profile field edits, avatar uploads, cover uploads and QR resets set or
//! replace the account's own state without sending irreversible messages to
//! peers, so none of these routes require an `Idempotency-Key`.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use axum::body::{Body as HttpBody, Bytes};
use axum::http::header;
use wechat_core::{
    OwnProfilePatchInput, OwnProfileView, OwnQrCodeStyle, MAX_PROFILE_IMAGE_INPUT_BYTES,
};
use wechat_error::codes;

const QR_CODE_URL_HEADER: &str = "x-qr-code-url";
const QR_CODE_FOOTER_HEADER: &str = "x-qr-code-footer";

pub(super) fn routes() -> Router<App> {
    let image_limit = DefaultBodyLimit::max(MAX_PROFILE_IMAGE_INPUT_BYTES + 64 * 1024);
    Router::new()
        .api_route(
            "/v1/accounts/{a}/profile",
            get(get_profile).patch(patch_profile),
        )
        .api_route(
            "/v1/accounts/{a}/profile/avatar",
            get(get_avatar).put(put_avatar).layer(image_limit),
        )
        .api_route(
            "/v1/accounts/{a}/profile/cover",
            get(get_cover).put(put_cover).layer(image_limit),
        )
        .api_route("/v1/accounts/{a}/profile/qr-code", get(get_qr_code))
        .api_route(
            "/v1/accounts/{a}/profile/qr-code/reset",
            post(reset_qr_code),
        )
}

/// Query parameters for `GET /v1/accounts/{a}/profile`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnProfileQuery {
    /// When true, fetch fresh fields from WeChat via `getprofile` instead of
    /// returning the cached projection. Defaults to false.
    #[serde(default)]
    pub refresh: bool,
}

/// Query parameters for `PUT /v1/accounts/{a}/profile/cover`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnCoverUploadQuery {
    /// Optional vertical crop offset between `-1.0` and `1.0` (0 = centered).
    #[serde(default)]
    pub offset: Option<f32>,
}

/// Query parameters for reading or resetting the account's own QR code.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnQrCodeQuery {
    /// Visual style to render for the account's QR code: `classic` (default) or `colorful`.
    #[serde(default)]
    pub style: OwnQrCodeStyle,
}

/// Interface listing rows for the personal-profile routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile",
        id: "ownProfile",
        tag: "profile",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::Type("OwnProfileQuery"),
        response: Body::Type("OwnProfileView"),
        status: 200,
        sdk: &[("response", "OwnProfileView")],
        summary: "Read the logged-in account's personal profile (nickname, WeChat ID, gender, region, signature, pat suffix, avatar and Moments cover metadata). Fetches from WeChat on first read or when refresh=true.",
    },
    Route {
        method: "PATCH",
        path: "/v1/accounts/{a}/profile",
        id: "updateOwnProfile",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("OwnProfilePatchInput"),
        query: Body::None,
        response: Body::Type("OwnProfileView"),
        status: 200,
        sdk: &[("request", "OwnProfilePatchInput"), ("response", "OwnProfileView")],
        summary: "Update one or more personal profile fields (nickname, gender, region, signature, pat suffix) on WeChat and project the refreshed result. Takes no idempotency key; repeating sets the same values.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "ownAvatar",
        tag: "profile",
        scope: Scope::One("media"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Bytes("image/*"),
        status: 200,
        sdk: &[],
        summary: "Read the logged-in account's own avatar image from the profile, fetching and caching it from WeChat if absent.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "updateOwnAvatar",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Bytes("image/*"),
        query: Body::None,
        response: Body::Type("OwnProfileView"),
        status: 200,
        sdk: &[("response", "OwnProfileView")],
        summary: "Upload a new profile avatar image (JPEG, PNG, WebP or GIF, up to 10 MiB; prepared as metadata-free PNG or JPEG up to 2560px) and return the refreshed personal profile.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/cover",
        id: "ownCover",
        tag: "profile",
        scope: Scope::One("media"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Bytes("image/*"),
        status: 200,
        sdk: &[],
        summary: "Read the logged-in account's current Moments cover photo, or return 404 own_cover_not_set when none is set.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/profile/cover",
        id: "updateOwnCover",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Bytes("image/*"),
        query: Body::Type("OwnCoverUploadQuery"),
        response: Body::Type("OwnProfileView"),
        status: 200,
        sdk: &[("response", "OwnProfileView")],
        summary: "Upload a new Moments cover photo (JPEG, PNG, WebP or GIF, up to 10 MiB) with optional vertical crop offset and return the refreshed personal profile.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/qr-code",
        id: "ownQrCode",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::Type("OwnQrCodeQuery"),
        response: Body::Bytes("image/*"),
        status: 200,
        sdk: &[],
        summary: "Fetch the logged-in account's personal QR code live from WeChat without storing it. Returns the image bytes with x-qr-code-url and optional x-qr-code-footer headers.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/profile/qr-code/reset",
        id: "resetOwnQrCode",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::Type("OwnQrCodeQuery"),
        response: Body::Bytes("image/*"),
        status: 200,
        sdk: &[],
        summary: "Revoke the logged-in account's previous personal QR code link and return the newly issued QR code image with updated x-qr-code-url header.",
    },
];

async fn get_profile(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<OwnProfileQuery>,
) -> ApiResult<Json<OwnProfileView>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.own_profile(&a, q.refresh).await?))
}

async fn patch_profile(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<OwnProfilePatchInput>,
) -> ApiResult<Json<OwnProfileView>> {
    c.require(Some(&a), "admin")?;
    Ok(Json(app.core.update_own_profile(&a, input).await?))
}

async fn get_avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let media = app.core.own_avatar(&a).await?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-cache".into()),
            ("etag", format!("\"{}\"", media.sha256)),
        ],
        media.bytes,
    )
        .into_response())
}

async fn put_avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    body: Bytes,
) -> ApiResult<Json<OwnProfileView>> {
    c.require(Some(&a), "admin")?;
    if body.is_empty() || body.len() > MAX_PROFILE_IMAGE_INPUT_BYTES {
        return Err(ApiError::new(
            if body.is_empty() {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::PAYLOAD_TOO_LARGE
            },
            if body.is_empty() {
                codes::INVALID_OWN_PROFILE_IMAGE.as_str()
            } else {
                codes::IMAGE_SIZE_LIMIT.as_str()
            },
        ));
    }
    Ok(Json(app.core.update_own_avatar(&a, body.to_vec()).await?))
}

fn cover_response(cover: wechat_core::OwnCoverImage, headers: &HeaderMap) -> ApiResult<Response> {
    let etag = format!("\"{}\"", cover.revision);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| wechat_core::etag_matches(value, &etag))
    {
        return Ok(Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::CACHE_CONTROL, "private, no-cache")
            .header(header::ETAG, etag)
            .body(HttpBody::empty())
            .map_err(anyhow::Error::from)?);
    }
    Ok((
        [
            ("content-type", cover.media_type),
            ("cache-control", "private, no-cache".into()),
            ("etag", etag),
        ],
        cover.bytes,
    )
        .into_response())
}

async fn get_cover(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let cover = app.core.own_cover(&a).await?;
    cover_response(cover, &headers)
}

async fn put_cover(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<OwnCoverUploadQuery>,
    body: Bytes,
) -> ApiResult<Json<OwnProfileView>> {
    c.require(Some(&a), "admin")?;
    if body.is_empty() || body.len() > MAX_PROFILE_IMAGE_INPUT_BYTES {
        return Err(ApiError::new(
            if body.is_empty() {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::PAYLOAD_TOO_LARGE
            },
            if body.is_empty() {
                codes::INVALID_OWN_PROFILE_IMAGE.as_str()
            } else {
                codes::IMAGE_SIZE_LIMIT.as_str()
            },
        ));
    }
    Ok(Json(
        app.core
            .update_own_cover(&a, body.to_vec(), q.offset)
            .await?,
    ))
}

fn percent_encode_header(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        if (0x20..0x7f).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn qr_response(image: wechat_core::OwnQrImage) -> Response {
    let mut response = (
        [
            ("content-type", image.media_type),
            ("cache-control", "private, no-store"),
        ],
        image.bytes,
    )
        .into_response();
    if let Some(url) = image.url.and_then(|v| v.parse().ok()) {
        response.headers_mut().insert(QR_CODE_URL_HEADER, url);
    }
    if !image.footer.is_empty() {
        let encoded = percent_encode_header(&image.footer);
        if let Ok(header) = encoded.parse() {
            response.headers_mut().insert(QR_CODE_FOOTER_HEADER, header);
        }
    }
    response
}

async fn get_qr_code(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<OwnQrCodeQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "admin")?;
    let image = app.core.own_qr_code(&a, q.style, false).await?;
    Ok(qr_response(image))
}

async fn reset_qr_code(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<OwnQrCodeQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "admin")?;
    let image = app.core.own_qr_code(&a, q.style, true).await?;
    Ok(qr_response(image))
}

#[cfg(test)]
#[path = "own_profile_tests.rs"]
mod tests;
