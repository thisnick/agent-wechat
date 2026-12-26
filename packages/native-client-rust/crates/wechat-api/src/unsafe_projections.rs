//! Opt-in local message projection and undo routes
//! (`POST /v1/accounts/{a}/unsafe/projections/messages` and
//! `DELETE /v1/accounts/{a}/unsafe/projections/{id}`).
//!
//! All routes require `allowUnsafeProtocol = true` in `server/config.toml` and
//! a dedicated `unsafe-save` scoped token (refusing both the owner token and
//! `admin`), return `Cache-Control: no-store`, and stay hidden from the public
//! docs site and standard SDK while remaining listed in `interfaces/`.

use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use wechat_core::{
    UnsafeMessageProjectionRequest, UnsafeMessageProjectionResponse,
    UnsafeMessageProjectionUndoResponse,
};
use wechat_error::codes;

/// Per-route JSON body cap covering up to 4 MiB content plus summary, source XML and framing.
const MAX_UNSAFE_PROJECTION_HTTP_BODY_BYTES: usize = 5 * 1024 * 1024;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/unsafe/projections/messages",
            post(post_unsafe_message_projection),
        )
        .api_route(
            "/v1/accounts/{a}/unsafe/projections/{id}",
            axum::routing::delete(delete_unsafe_projection),
        )
        .layer(DefaultBodyLimit::max(MAX_UNSAFE_PROJECTION_HTTP_BODY_BYTES))
        .layer(middleware::from_fn(crate::unsafe_rpc::no_store_response))
}

/// Interface listing rows for opt-in unsafe local projection routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/unsafe/projections/messages",
        id: "unsafeProjectMessage",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-save"),
        idempotency: Idempotency::No,
        request: Body::Type("UnsafeMessageProjectionRequest"),
        query: Body::None,
        response: Body::Type("UnsafeMessageProjectionResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: Save one outgoing or incoming message locally into the exclusively owned official profile with body-free sidecar provenance and origin unsafe_local (unread=false, no sync cursor change, no downloads or network calls, ignored by OpenClaw). Refuses type 50 and VoIP XML. Real sync always wins over a projected row. Disabled by default (allowUnsafeProtocol = true), refuses the owner token and admin, requires scope unsafe-save. Saved items cannot be undone without a backup once superseded by real sync or copied elsewhere.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/unsafe/projections/{id}",
        id: "unsafeUndoProjection",
        tag: "unsafe",
        scope: Scope::Unsafe("unsafe-save"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("UnsafeMessageProjectionUndoResponse"),
        status: 200,
        sdk: &[],
        summary: "UNSUPPORTED: Undo one active local message projection created by POST /unsafe/projections/messages, restoring the chat summary. Refuses any message that does not carry an active unsafe-projection record or has already been superseded by real sync (409 unsafe_projection_superseded). Never recalls a message on WeChat.",
    },
];

async fn post_unsafe_message_projection(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    body: axum::body::Body,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-save",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_SAVE_SCOPE_REQUIRED,
    )?;
    let raw_bytes = axum::body::to_bytes(body, MAX_UNSAFE_PROJECTION_HTTP_BODY_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                codes::INVALID_UNSAFE_PROJECTION.as_str(),
            )
        })?;
    let input: UnsafeMessageProjectionRequest =
        serde_json::from_slice(&raw_bytes).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                codes::INVALID_UNSAFE_PROJECTION.as_str(),
            )
        })?;
    let response: UnsafeMessageProjectionResponse =
        app.core.project_unsafe_message(&a, &input).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

async fn delete_unsafe_projection(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require_unsafe(
        &a,
        "unsafe-save",
        app.core.allows_unsafe_protocol(),
        codes::UNSAFE_SAVE_SCOPE_REQUIRED,
    )?;
    let response: UnsafeMessageProjectionUndoResponse =
        app.core.undo_unsafe_projection(&a, &id).await?;
    Ok((StatusCode::OK, Json(response)).into_response())
}

#[cfg(test)]
#[path = "unsafe_projections_tests.rs"]
mod tests;
