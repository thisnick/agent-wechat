//! Resource-oriented local sticker views and owned-media preparation.
use super::*;
use wechat_core::{
    CustomStickerSource, MediaJob, StickerAccount, StickerId, StickerPackId, StickerPreparationId,
    StickerPreparationRequest,
};
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/sticker-packs/{id}/membership",
            axum::routing::put(add_pack).delete(remove_pack),
        )
        .api_route("/v1/accounts/{a}/sticker-collections", get(collections))
        .api_route("/v1/accounts/{a}/sticker-packs", get(packs))
        .api_route("/v1/accounts/{a}/sticker-packs/{id}", get(pack))
        .api_route(
            "/v1/accounts/{a}/sticker-packs/{id}/stickers",
            get(pack_items),
        )
        .api_route(
            "/v1/accounts/{a}/sticker-packs/{id}/stickers/{stickerId}",
            get(pack_item),
        )
        .api_route("/v1/accounts/{a}/sticker-syncs", post(sync))
        .api_route("/v1/accounts/{a}/sticker-downloads", post(download))
        .api_route("/v1/accounts/{a}/sticker-preparations", post(prepare))
        .api_route(
            "/v1/accounts/{a}/sticker-preparations/{id}",
            get(preparation),
        )
        .api_route("/v1/accounts/{a}/custom-stickers", get(custom).post(add))
        .api_route(
            "/v1/accounts/{a}/custom-stickers/{id}",
            get(custom_item).patch(move_item).delete(remove),
        )
}
async fn prepare(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<StickerPreparationRequest>,
) -> ApiResult<impl IntoResponse> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let job = app.core.stickers(&a)?.prepare(key, input).await?;
    let location = format!(
        "/v1/accounts/{}/sticker-preparations/{}",
        job.account_id, job.id
    );
    Ok((StatusCode::ACCEPTED, [("location", location)], Json(job)))
}
async fn preparation(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<MediaJob>> {
    c.require(Some(&a), "media")?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerPreparationId::parse(&id)?;
    Ok(Json(stickers.preparation(&id).await?))
}
async fn custom(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<impl IntoResponse> {
    c.require(Some(&a), "media")?;
    let saved = app.core.stickers(&a)?.list().await?;
    Ok(([("etag", format!("\"{}\"", saved.revision))], Json(saved)))
}
async fn custom_item(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::CustomSticker>> {
    c.require(Some(&a), "media")?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerId::parse(&id)?;
    Ok(Json(stickers.get(&id).await?))
}

fn collection_match(headers: &HeaderMap) -> ApiResult<String> {
    let value = headers
        .get("if-match")
        .ok_or(ApiError::new(
            StatusCode::PRECONDITION_REQUIRED,
            "sticker_revision_required",
        ))?
        .to_str()
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_sticker_revision"))?;
    let revision = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_sticker_revision",
        ))?;
    Ok(revision.to_owned())
}
fn submitted_job(job: MediaJob) -> Response {
    let location = format!("/v1/accounts/{}/media-jobs/{}", job.account_id, job.id);
    (StatusCode::ACCEPTED, [("location", location)], Json(job)).into_response()
}
async fn add(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::AddCustomStickerRequest>,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let job = match input.source {
        CustomStickerSource::Prepared { preparation_id } => {
            let id = StickerPreparationId::parse(preparation_id)?;
            stickers.add_prepared(key, &id).await?
        }
        CustomStickerSource::Message {
            message_id,
            asset_id,
        } => stickers.save_received(key, &message_id, &asset_id).await?,
    };
    Ok(submitted_job(job))
}
async fn move_item(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::MoveCustomStickerRequest>,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let revision = collection_match(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerId::parse(&id)?;
    let after = input.position.after_id.map(StickerId::parse).transpose()?;
    let result = stickers
        .move_after(key, &id, after.as_ref(), &revision)
        .await;
    mutation_result(&stickers, result).await
}
async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let revision = collection_match(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerId::parse(&id)?;
    let result = stickers.remove(key, &id, &revision).await;
    mutation_result(&stickers, result).await
}
async fn mutation_result(
    stickers: &StickerAccount,
    result: Result<MediaJob>,
) -> ApiResult<Response> {
    match result.map_err(ApiError::from) {
        Ok(job) => Ok(submitted_job(job)),
        Err(error) if error.status == StatusCode::PRECONDITION_FAILED => {
            let saved = stickers.list().await?;
            Ok((StatusCode::PRECONDITION_FAILED, [("etag",format!("\"{}\"",saved.revision))],
                Json(json!({"error":{"code":"sticker_revision_mismatch", "currentRevision":saved.revision}}))).into_response())
        }
        Err(error) => Err(error),
    }
}

async fn sync(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::StickerSyncRequest>,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let job = app.core.stickers(&a)?.sync(key, input.scope).await?;
    Ok(submitted_job(job))
}
async fn download(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<wechat_core::StickerDownloadRequest>,
) -> ApiResult<Response> {
    c.require(Some(&a), "media")?;
    let key = idempotency_key(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let job = match (input.pack_id, input.sticker_id, input.asset_id) {
        (Some(pack), item, None) => {
            let pack = StickerPackId::parse(pack)?;
            let item = item.map(StickerId::parse).transpose()?;
            stickers.acquire_pack(key, &pack, item.as_ref()).await?
        }
        (None, Some(item), None) => stickers.acquire(key, &StickerId::parse(item)?).await?,
        (None, None, Some(asset)) => stickers.acquire_preview(key, &asset).await?,
        _ => return Err(anyhow::Error::from(codes::INVALID_STICKER_DOWNLOAD).into()),
    };
    Ok(submitted_job(job))
}

/// Filters for account-added membership or a page of the available feed.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StickerPackQuery {
    /// Select `added` for the complete canonical account list; omission browses the feed.
    membership: Option<StickerMembershipFilter>,
    /// Opaque available-feed continuation returned by the preceding page.
    cursor: Option<String>,
}
/// Supported membership list filter.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum StickerMembershipFilter {
    /// Every pack in the account's canonical added list.
    Added,
}
/// Locale used to choose optional official captions.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StickerLanguageQuery {
    /// Exact official locale; literal `default` is the fallback. Defaults to `en`.
    language: Option<String>,
}
async fn collections(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<wechat_core::StickerCollections>> {
    c.require(Some(&a), "media")?;
    Ok(Json(app.core.stickers(&a)?.collections().await?))
}
async fn packs(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(query): Query<StickerPackQuery>,
) -> ApiResult<Json<wechat_core::StickerPackList>> {
    c.require(Some(&a), "media")?;
    if query.membership.is_some() {
        if query.cursor.is_some() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_sticker_pack_query",
            ));
        }
        return Ok(Json(app.core.stickers(&a)?.packs().await?));
    }
    Ok(Json(
        app.core
            .stickers(&a)?
            .browse(query.cursor.as_deref())
            .await?,
    ))
}

async fn pack(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::StickerPack>> {
    c.require(Some(&a), "media")?;
    let id = StickerPackId::parse(&id)?;
    Ok(Json(app.core.stickers(&a)?.pack(&id).await?))
}

async fn pack_items(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(query): Query<StickerLanguageQuery>,
) -> ApiResult<Json<wechat_core::StickerPackStickers>> {
    c.require(Some(&a), "media")?;
    let id = StickerPackId::parse(&id)?;
    Ok(Json(
        app.core
            .stickers(&a)?
            .items(&id, query.language.as_deref().unwrap_or("en"))
            .await?,
    ))
}

async fn pack_item(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id, sticker)): Path<(String, String, String)>,
    Query(query): Query<StickerLanguageQuery>,
) -> ApiResult<Json<wechat_core::StickerPackSticker>> {
    c.require(Some(&a), "media")?;
    let id = StickerPackId::parse(&id)?;
    let items = app
        .core
        .stickers(&a)?
        .items(&id, query.language.as_deref().unwrap_or("en"))
        .await?;
    Ok(Json(
        items
            .items
            .into_iter()
            .find(|item| item.id == sticker)
            .ok_or(ApiError::new(
                StatusCode::NOT_FOUND,
                "sticker_pack_item_not_found",
            ))?,
    ))
}

/// Empty membership representation. Adding a pack does not purchase it or acquire media.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StickerPackMembershipRequest {}
async fn add_pack(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(_input): Json<StickerPackMembershipRequest>,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerPackId::parse(&id)?;
    Ok(submitted_job(stickers.add_pack(key, &id).await?))
}
async fn remove_pack(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let stickers = app.core.stickers(&a)?;
    let id = StickerPackId::parse(&id)?;
    Ok(submitted_job(stickers.remove_pack(key, &id).await?))
}

#[cfg(test)]
#[path = "stickers_tests.rs"]
mod tests;
