//! Messages pinned at the top of a group for every member. WeChat keeps the
//! list, so each request reads it live; like the official client, the daemon also
//! saves it in the profile.
//!
//! Pinning and unpinning take no `Idempotency-Key`: the daemon reads the list
//! first and sends nothing when the message already is as asked, so repeating
//! a request, also after a lost reply, changes nothing more.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/groups/{id}/pins", get(list).post(add))
        .api_route(
            "/v1/accounts/{a}/groups/{id}/pins/{pin}",
            axum::routing::delete(remove),
        )
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/groups/{id}/pins",
        id: "listGroupPins",
        tag: "groups",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("GroupPinList"),
        status: 200,
        sdk: &[("response", "GroupPinList")],
        summary: "List the messages pinned at the top of a joined group, read live from WeChat.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/groups/{id}/pins",
        id: "pinGroupMessage",
        tag: "groups",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("GroupPinRequest"),
        query: Body::None,
        response: Body::Type("GroupPin"),
        status: 200,
        sdk: &[("request", "GroupPinRequest"), ("response", "GroupPin")],
        summary: "Pin a saved message at the top of a joined group for every member, and return the pin. A message that is already pinned is returned as it is, so no Idempotency-Key is needed; after `group_pin_uncertain`, send the request again. A group holds five pins: a sixth is refused with `group_pin_limit_reached`, which names the earliest pin, unless `replaceEarliest` is true. WeChat decides who may change pins, and its refusal is `group_pin_rejected`.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/groups/{id}/pins/{pin}",
        id: "unpinGroupMessage",
        tag: "groups",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("GroupPin"),
        status: 200,
        sdk: &[("response", "GroupPin")],
        summary: "Remove a pin from a joined group for every member, and return the removed pin. A pin that is already gone is `group_pin_not_found`, so no Idempotency-Key is needed.",
    },
];

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::GroupPinList>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.groups(&a).pins(&id).await?))
}

async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<wechat_core::GroupPinRequest>,
) -> ApiResult<Json<wechat_core::GroupPin>> {
    c.require(Some(&a), "admin")?;
    let groups = app.core.groups(&a);
    Ok(Json(groups.pin_message(&id, &input).await?))
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, pin)): Path<(String, String, String)>,
) -> ApiResult<Json<wechat_core::GroupPin>> {
    c.require(Some(&a), "admin")?;
    let pin: u32 = pin
        .parse()
        .map_err(|_| anyhow::Error::from(codes::GROUP_PIN_ID_INVALID))?;
    Ok(Json(app.core.groups(&a).unpin_message(&id, pin).await?))
}
