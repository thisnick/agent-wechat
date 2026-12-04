//! Contact list, live lookup and avatar reads. `lib.rs` registers these routes,
//! inside its request-size limit; all of them reach the account through
//! `ContactAccount`.
use super::*;

pub(super) async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<PageQuery>,
) -> ApiResult<Response> {
    c.require(Some(&a), "read")?;
    let q = q.catalog()?;
    let (value, timing) = app.core.contact_account(&a).list(q).await?;
    Ok(timed_response(
        checked::<contracts::NativePage<contracts::NativeContact>>(value)?,
        timing,
    ))
}
pub(super) async fn avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let media = app.core.contact_account(&a).avatar(&id).await?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-store".into()),
        ],
        media.bytes,
    )
        .into_response())
}
pub(super) async fn card_avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let media = app.core.contact_account(&a).card_avatar(&id).await?;
    Ok((
        [
            ("content-type", media.media_type),
            ("cache-control", "private, no-store".into()),
        ],
        media.bytes,
    )
        .into_response())
}
/// Request to look up one or two contacts live on WeChat.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ContactLookupRequest {
    /// One or two distinct contact IDs to look up.
    ids: Vec<String>,
}
pub(super) async fn lookup(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<ContactLookupRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.contact_account(&a).lookup(input.ids).await?))
}

#[cfg(test)]
#[path = "contacts_tests.rs"]
mod tests;
