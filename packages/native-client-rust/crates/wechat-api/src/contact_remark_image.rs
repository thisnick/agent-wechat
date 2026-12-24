//! A contact's private remark image: read, set or remove. Only this account
//! sees it, and repeating a change leaves the same state, so none of these
//! routes takes an `Idempotency-Key`.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use axum::body::Bytes;
use axum::http::header;
use wechat_core::MAX_PROFILE_IMAGE_INPUT_BYTES;
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    let image_limit = DefaultBodyLimit::max(MAX_PROFILE_IMAGE_INPUT_BYTES + 64 * 1024);
    Router::new().api_route(
        "/v1/accounts/{a}/contacts/{id}/remark-image",
        get(read)
            .put(set)
            .merge(axum::routing::delete(remove))
            .layer(image_limit),
    )
}

/// Interface listing rows for the remark-image routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/contacts/{id}/remark-image",
        id: "contactRemarkImage",
        tag: "contacts",
        scope: Scope::One("media"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Bytes("image/*"),
        status: 200,
        sdk: &[],
        summary: "Download a contact's private remark image from WeChat, or return 404 contact_remark_image_not_set when there is none. The ETag is the contact's `remarkImageRevision`.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/contacts/{id}/remark-image",
        id: "setContactRemarkImage",
        tag: "contacts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Bytes("image/*"),
        query: Body::None,
        response: Body::Type("NativeContact"),
        status: 200,
        sdk: &[("response", "NativeContact")],
        summary: "Set or replace a contact's private remark image (JPEG, PNG, WebP or GIF, up to 10 MiB; sent as a metadata-free JPEG up to 1440px) and return the contact. `remarkPending` is true until the contact is looked up again, which saves the new `remarkImageRevision`.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/contacts/{id}/remark-image",
        id: "removeContactRemarkImage",
        tag: "contacts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("NativeContact"),
        status: 200,
        sdk: &[("response", "NativeContact")],
        summary: "Remove a contact's private remark image and return the contact. `remarkPending` is true until the contact is looked up again, which clears `remarkImageRevision`.",
    },
];

async fn read(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let contacts = app.core.contact_account(&a);
    let caching = |revision: &str| {
        [
            (header::CACHE_CONTROL, "private, no-cache".to_owned()),
            (header::ETAG, format!("\"{revision}\"")),
        ]
    };
    // The revision comes from the saved contact, so an unchanged image isn't
    // downloaded again.
    if let Some(held) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    {
        let current = caching(&contacts.remark_image_revision(&id).await?);
        if wechat_core::etag_matches(held, &current[1].1) {
            return Ok((StatusCode::NOT_MODIFIED, current).into_response());
        }
    }
    let image = contacts.remark_image(&id).await?;
    Ok((
        caching(&image.revision),
        [(header::CONTENT_TYPE, image.media_type)],
        image.bytes,
    )
        .into_response())
}

async fn set(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    if body.is_empty() {
        return Err(anyhow::Error::from(codes::INVALID_CONTACT_REMARK_IMAGE).into());
    }
    if body.len() > MAX_PROFILE_IMAGE_INPUT_BYTES {
        return Err(anyhow::Error::from(codes::IMAGE_SIZE_LIMIT).into());
    }
    let contacts = app.core.contact_account(&a);
    checked::<contracts::NativeContact>(contacts.set_remark_image(&id, body.to_vec()).await?)
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    let contacts = app.core.contact_account(&a);
    checked::<contracts::NativeContact>(contacts.remove_remark_image(&id).await?)
}
