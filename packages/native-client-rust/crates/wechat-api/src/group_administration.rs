//! A group's administrators, and whether new members need approval.
//!
//! These take no `Idempotency-Key`: each sets a value the owner can set back,
//! the daemon sends nothing when the group already is as asked, and it reports
//! success only after the group, read again from WeChat, shows the change.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/groups/{id}/administrators/{username}",
            axum::routing::put(add).delete(remove),
        )
        .api_route(
            "/v1/accounts/{a}/groups/{id}/join-approval",
            axum::routing::put(join_approval),
        )
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/groups/{id}/administrators/{username}",
        id: "addGroupAdministrator",
        tag: "groups",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("GroupAdministrators"),
        status: 200,
        sdk: &[("response", "GroupAdministrators")],
        summary: "Make a member an administrator of a joined group, and return the group's administrators. Repeating it changes nothing, so no Idempotency-Key is needed; after `group_change_uncertain`, send the request again. WeChat normally lets only the owner do this, and its refusal is `group_change_rejected`.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/groups/{id}/administrators/{username}",
        id: "removeGroupAdministrator",
        tag: "groups",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("GroupAdministrators"),
        status: 200,
        sdk: &[("response", "GroupAdministrators")],
        summary: "Take the administrator role away from a member of a joined group, and return the group's administrators. The member stays in the group. Repeating it changes nothing, so no Idempotency-Key is needed.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/groups/{id}/join-approval",
        id: "setGroupJoinApproval",
        tag: "groups",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("GroupJoinApproval"),
        query: Body::None,
        response: Body::Type("GroupJoinApproval"),
        status: 200,
        sdk: &[("request", "GroupJoinApproval"), ("response", "GroupJoinApproval")],
        summary: "Set whether new members of a joined group need approval, and return the setting WeChat then has. Repeating it changes nothing, so no Idempotency-Key is needed; after `group_change_uncertain`, send the request again. The group's `joinApproval` shows the saved setting.",
    },
];

async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, username)): Path<(String, String, String)>,
) -> ApiResult<Json<wechat_core::GroupAdministrators>> {
    c.require(Some(&a), "admin")?;
    let groups = app.core.groups(&a);
    Ok(Json(groups.set_administrator(&id, &username, true).await?))
}

async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, username)): Path<(String, String, String)>,
) -> ApiResult<Json<wechat_core::GroupAdministrators>> {
    c.require(Some(&a), "admin")?;
    let groups = app.core.groups(&a);
    Ok(Json(groups.set_administrator(&id, &username, false).await?))
}

async fn join_approval(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<wechat_core::GroupJoinApproval>,
) -> ApiResult<Json<wechat_core::GroupJoinApproval>> {
    c.require(Some(&a), "admin")?;
    let groups = app.core.groups(&a);
    Ok(Json(groups.set_join_approval(&id, input.required).await?))
}
