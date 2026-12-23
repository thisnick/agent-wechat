//! Unified `POST /v1/accounts/{a}/sends` route handler.
use super::*;
use wechat_core::MediaSendRequest;
use wechat_error::codes;

/// Refuse non-null `quote` on send kinds that do not support compact or app-message replies.
fn reject_unsupported_quote_kind(input: &Value) -> ApiResult<()> {
    if input.get("quote").is_some_and(|v| !v.is_null())
        && input
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| {
                matches!(
                    kind,
                    "file" | "share" | "music" | "contact_card" | "location" | "group_note" | "pat"
                )
            })
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            codes::UNSUPPORTED_QUOTE_SEND_KIND.as_str(),
        ));
    }
    Ok(())
}

fn accepted_json<T: serde::Serialize>(value: T) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(value).map_err(anyhow::Error::from)?),
    ))
}

async fn send_media_or_sticker(
    app: &App,
    c: &Claims,
    a: String,
    key: &str,
    kind: &str,
    input: Value,
) -> ApiResult<(StatusCode, Json<Value>)> {
    match kind {
        "sticker" => {
            let request: wechat_core::StickerSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            if request.quote.is_some() {
                c.require(Some(&a), "read")?;
            }
            let (core, account) = (app.core.clone(), a);
            let stickers = super::work(move || core.stickers(&account)).await?;
            let job = stickers.send(key, request).await?;
            accepted_json(job)
        }
        "media_batch" => {
            let request: wechat_core::MediaBatchSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            if request.quote.is_some() {
                c.require(Some(&a), "read")?;
            }
            let (core, key) = (app.core.clone(), key.to_owned());
            let job = super::work(move || core.send_media_batch(&a, &key, request)).await?;
            accepted_json(job)
        }
        _ => {
            let request: MediaSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            if request.quote.is_some() {
                c.require(Some(&a), "read")?;
            }
            let (core, key) = (app.core.clone(), key.to_owned());
            let job = super::work(move || core.send_media(&a, &key, request)).await?;
            accepted_json(job)
        }
    }
}

async fn send_text(
    app: &App,
    c: &Claims,
    a: &str,
    key: &str,
    mut input: Value,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if let Some(object) = input.as_object_mut() {
        object.remove("kind");
    }
    let request: TextSend = serde_json::from_value(input)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
    if let Some(mentions) = &request.mentions {
        mentions
            .validate()
            .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_mentions"))?;
        if !request.thread_id.ends_with("@chatroom") {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "mentions_require_group",
            ));
        }
    }
    let send = if let Some(reference) = request.quote {
        c.require(Some(a), "read")?;
        app.core
            .send_quoted_text_with_mentions(
                a,
                key,
                &request.thread_id,
                &request.text,
                reference,
                request.mentions,
            )
            .await?
    } else if let Some(mentions) = request.mentions {
        app.core
            .send_mentioned_text(a, key, &request.thread_id, &request.text, mentions)
            .await?
    } else {
        app.core
            .send_text(a, key, &request.thread_id, &request.text)
            .await?
    };
    accepted_json(send)
}

pub(super) async fn send(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = super::idempotency_key(&headers)?;
    reject_unsupported_quote_kind(&input)?;
    let kind = input.get("kind").and_then(Value::as_str).map(str::to_owned);
    match kind.as_deref() {
        Some("contact_card") => {
            let request: wechat_core::ContactCardSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            request.validate().map_err(|_| {
                ApiError::new(StatusCode::BAD_REQUEST, "invalid_contact_card_request")
            })?;
            accepted_json(app.core.send_contact_card(&a, key, request).await?)
        }
        Some("location") => {
            let request: wechat_core::LocationSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            accepted_json(app.core.send_location(&a, key, request).await?)
        }
        Some("share" | "music") => {
            let request: wechat_core::ShareSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            request
                .validate()
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_share_request"))?;
            accepted_json(app.core.send_share(&a, key, request).await?)
        }
        Some("group_note") => {
            let request: wechat_core::GroupNoteSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            // Joining reads the note's newest copy from the profile.
            c.require(Some(&a), "read")?;
            accepted_json(app.core.send_group_note(&a, key, request).await?)
        }
        Some("pat") => {
            let request: wechat_core::PatSendRequest = serde_json::from_value(input)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_request"))?;
            request
                .validate()
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_pat_request"))?;
            accepted_json(app.core.send_pat(&a, key, request).await?)
        }
        Some(other) if other != "text" => {
            send_media_or_sticker(&app, &c, a, key, other, input).await
        }
        None if input.get("kind").is_some() => {
            // Non-string `kind` fails MediaSendRequest deserialization as `invalid_request`.
            send_media_or_sticker(&app, &c, a, key, "", input).await
        }
        _ => send_text(&app, &c, &a, key, input).await,
    }
}

#[cfg(test)]
#[path = "media_reply_tests.rs"]
mod reply_tests;
