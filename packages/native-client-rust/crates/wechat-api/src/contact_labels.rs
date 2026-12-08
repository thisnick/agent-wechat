//! Contact labels (tags): the account's label list, read from the profile,
//! and a refresh from WeChat. A contact's own labels are part of
//! `NativeContact`.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/contact-labels", get(list))
        .api_route("/v1/accounts/{a}/contact-labels/refresh", post(refresh))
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
    let operation = app.core.contact_account(&a).refresh_labels()?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
}
