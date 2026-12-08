//! Contact labels (tags): the account's label list, read from the profile, a
//! refresh from WeChat, and creating, renaming and deleting labels. A
//! contact's own labels are part of `NativeContact` and change through
//! `PATCH /contacts/{id}`.
//!
//! Creating, renaming and deleting take no `Idempotency-Key` (one sent is
//! ignored): each request is its own operation, and retrying is safe. A create
//! for a name a label already has returns that label, a rename to the current
//! name sends nothing, and deleting a label that is gone returns 404
//! `contact_label_not_found`.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/contact-labels", get(list).post(create))
        .api_route("/v1/accounts/{a}/contact-labels/refresh", post(refresh))
        .api_route(
            "/v1/accounts/{a}/contact-labels/{id}",
            axum::routing::patch(rename).delete(remove),
        )
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/contact-labels",
        id: "contactLabels",
        tag: "contacts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("NativeContactLabelList"),
        status: 200,
        sdk: &[("response", "NativeContactLabelList")],
        summary: "List the account's contact labels as saved in the profile, without asking WeChat.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/contact-labels/refresh",
        id: "refreshContactLabels",
        tag: "contacts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Fetch the account's contact labels from WeChat and save them in the profile. Poll the returned operation.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/contact-labels",
        id: "createContactLabel",
        tag: "contacts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("NativeContactLabelName"),
        query: Body::None,
        response: Body::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Create a contact label, or return the label that already has the name. The finished operation's result carries the label's ID and name, and `reused` when it already existed. Takes no idempotency key; retrying is safe.",
    },
    Route {
        method: "PATCH",
        path: "/v1/accounts/{a}/contact-labels/{id}",
        id: "renameContactLabel",
        tag: "contacts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("NativeContactLabelName"),
        query: Body::None,
        response: Body::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Rename a saved contact label, addressed by its ID. Takes no idempotency key; renaming a label to its current name sends nothing.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/contact-labels/{id}",
        id: "deleteContactLabel",
        tag: "contacts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Delete a saved contact label, addressed by its ID. WeChat removes it from its contacts. Takes no idempotency key; a label that is already gone returns 404 `contact_label_not_found`.",
    },
];

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    checked::<contracts::NativeContactLabelList>(app.core.contact_account(&a).labels().await?)
}

async fn refresh(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    contact_requests::accepted(app.core.contact_account(&a).refresh_labels()?)
}

/// A label ID from the path: a decimal `u32`.
fn label_id(id: &str) -> ApiResult<u32> {
    if id.is_empty() || id.len() > 10 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(anyhow::anyhow!(wechat_error::codes::CONTACT_LABEL_ID_INVALID).into());
    }
    id.parse()
        .map_err(|_| anyhow::anyhow!(wechat_error::codes::CONTACT_LABEL_ID_INVALID).into())
}

async fn create(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<contracts::NativeContactLabelName>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let contacts = app.core.contact_account(&a);
    contact_requests::accepted(contacts.create_label(input.name).await?)
}

async fn rename(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<contracts::NativeContactLabelName>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let id = label_id(&id)?;
    let contacts = app.core.contact_account(&a);
    contact_requests::accepted(contacts.rename_label(id, input.name).await?)
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let id = label_id(&id)?;
    contact_requests::accepted(app.core.contact_account(&a).delete_label(id).await?)
}
