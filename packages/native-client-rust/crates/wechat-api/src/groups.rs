//! Group routes: saved groups and members, live member lookups, refreshes, and
//! group and chat changes. Every handler reaches the account through
//! `GroupAccount`.
use super::*;
use crate::actions::started;
use wechat_core::GroupMutation;
use wechat_error::codes;

#[path = "group_administration.rs"]
pub(crate) mod administration;
#[path = "group_pins.rs"]
pub(crate) mod pins;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/groups", get(list).post(create))
        .api_route("/v1/accounts/{a}/groups/{id}", get(group).patch(update))
        .api_route("/v1/accounts/{a}/groups/{id}/refresh", post(refresh))
        .api_route("/v1/accounts/{a}/groups/{id}/qr-code", get(qr_code))
        .api_route("/v1/accounts/{a}/groups/{id}/leave", post(leave))
        .api_route("/v1/accounts/{a}/groups/{room}/lookup", get(lookup))
        .api_route(
            "/v1/accounts/{a}/groups/{room}/members",
            get(members).post(add).delete(remove),
        )
        .api_route(
            "/v1/accounts/{a}/groups/{id}/members/refresh",
            post(refresh_members),
        )
        .api_route(
            "/v1/accounts/{a}/groups/{id}/members/{username}",
            get(member),
        )
        .api_route(
            "/v1/accounts/{a}/groups/{id}/my-name",
            axum::routing::put(my_name),
        )
        .api_route(
            "/v1/accounts/{a}/groups/{id}/announcement",
            axum::routing::delete(clear_announcement).put(set_announcement),
        )
        .api_route(
            "/v1/accounts/{a}/threads/{id}/notifications",
            axum::routing::put(notifications),
        )
        .api_route("/v1/accounts/{a}/threads/{id}/pin", axum::routing::put(pin))
        .api_route(
            "/v1/accounts/{a}/threads/{id}/fold",
            axum::routing::put(fold),
        )
        .api_route("/v1/accounts/{a}/group-sync", post(sync))
        .merge(administration::routes())
        .merge(pins::routes())
}
async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    let (value, timing) = app.core.groups(&a).list(q).await.map_err(ApiError::from)?;
    Ok(timed_response(
        checked::<contracts::NativePage<contracts::NativeGroup>>(value)?,
        timing,
    ))
}
async fn group(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let value = app.core.groups(&a).get(&id).await.map_err(ApiError::from)?;
    checked::<contracts::NativeGroup>(value)
}
async fn members(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, room)): Path<(String, String)>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    Ok(Json(contracts::checked::<
        contracts::NativePage<contracts::NativeGroupMember>,
    >(
        app.core
            .groups(&a)
            .members(&room, q)
            .await
            .map_err(ApiError::from)?,
    )?))
}
/// Options for looking up one group.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RoomQuery {
    /// The member-list version you already know. Defaults to 0.
    #[serde(default)]
    version: u32,
}
async fn lookup(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, room)): Path<(String, String)>,
    Query(q): Query<RoomQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.groups(&a).lookup(&room, q.version).await?))
}
async fn refresh(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    started(app.core.groups(&a).refresh(&id)?)
}
/// The header that carries the code's text when WeChat sent it.
const QR_CODE_URL_HEADER: &str = "x-qr-code-url";
async fn qr_code(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    // The code lets anyone who scans it join, so it needs the scope that
    // changes membership.
    c.require(Some(&a), "admin")?;
    let image = app.core.groups(&a).qr_code(&id).await?;
    let mut response = (
        [
            ("content-type", image.media_type),
            ("cache-control", "private, no-store"),
        ],
        image.bytes,
    )
        .into_response();
    if let Some(url) = image.url.and_then(|url| url.parse().ok()) {
        response.headers_mut().insert(QR_CODE_URL_HEADER, url);
    }
    Ok(response)
}
async fn refresh_members(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    started(app.core.groups(&a).refresh_members(&id, 0)?)
}
async fn sync(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    started(app.core.groups(&a).sync(10)?)
}
async fn submit(
    app: App,
    c: Claims,
    a: String,
    headers: HeaderMap,
    action: GroupMutation,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    // A settings change sets a value: repeating it leaves the same result and
    // shows nothing to anyone, so any Idempotency-Key is ignored and each
    // request is its own attempt. Changes others can see keep their key.
    let generated;
    let key = if wechat_core::group_change_is_repeatable(&action) {
        generated = format!("generated:{:032x}", rand::random::<u128>());
        generated.as_str()
    } else {
        idempotency_key(&headers)?
    };
    let op = app.core.groups(&a).mutate(action, key).await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(op).map_err(anyhow::Error::from)?,
        )?,
    ))
}
async fn create(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupCreateRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::Create {
            members: input.members,
            name: input.name,
        },
    )
    .await
}
async fn update(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupUpdate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let action = match (input.name, input.remark, input.saved_to_contacts) {
        (Some(name), None, None) => GroupMutation::Rename { group_id: id, name },
        // An empty string clears the remark; one of only spaces is a mistake.
        (None, Some(remark), None) if remark.is_empty() || !remark.trim().is_empty() => {
            GroupMutation::Remark {
                group_id: id,
                remark: remark.trim().to_owned(),
            }
        }
        (None, None, Some(saved)) => GroupMutation::SaveToContacts {
            group_id: id,
            saved,
        },
        _ => return Err(anyhow::Error::from(codes::INVALID_GROUP_OPERATION).into()),
    };
    submit(app, c, a, headers, action).await
}
async fn leave(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(app, c, a, headers, GroupMutation::Leave { group_id: id }).await
}
async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupMembersRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::AddMembers {
            group_id: id,
            members: input.members,
        },
    )
    .await
}
async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupMembersRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::RemoveMembers {
            group_id: id,
            members: input.members,
        },
    )
    .await
}
async fn my_name(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupMyNameRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::MyName {
            group_id: id,
            display_name: input.display_name,
        },
    )
    .await
}
async fn set_announcement(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeGroupAnnouncementRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let text = input
        .text
        .replace("\r\n", "\n")
        .trim_matches([' ', '\n', '\r'])
        .to_owned();
    let action = GroupMutation::SetAnnouncement { group_id: id, text };
    submit(app, c, a, headers, action).await
}
async fn clear_announcement(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::ClearAnnouncement { group_id: id },
    )
    .await
}
async fn notifications(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeThreadNotificationsRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::Mute {
            thread_id: id,
            muted: input.muted,
        },
    )
    .await
}
async fn pin(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeThreadPinRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::Pin {
            thread_id: id,
            pinned: input.pinned,
        },
    )
    .await
}
async fn fold(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeThreadFoldRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    submit(
        app,
        c,
        a,
        headers,
        GroupMutation::Fold {
            thread_id: id,
            folded: input.folded,
        },
    )
    .await
}
async fn member(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, username)): Path<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let value = app
        .core
        .groups(&a)
        .member(&id, &username)
        .await
        .map_err(ApiError::from)?;
    checked::<contracts::NativeGroupMemberLookup>(value)
}
#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
