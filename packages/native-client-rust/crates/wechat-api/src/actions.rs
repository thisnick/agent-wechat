use super::*;
pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/settings",
            get(account_settings).patch(update_settings),
        )
        .api_route("/v1/accounts/{a}/storage", get(account_storage))
        .api_route(
            "/v1/accounts/{a}/messages/{id}/recall",
            post(recall_message),
        )
        .api_route("/v1/accounts/{a}/capabilities", get(capabilities))
        .api_route("/v1/accounts/{a}/connect", post(connect))
        .api_route("/v1/accounts/{a}/disconnect", post(disconnect))
        .api_route("/v1/accounts/{a}/logout", post(logout))
        .api_route("/v1/accounts/{a}/forget-credentials", post(forget))
        .api_route(
            "/v1/accounts/{a}/sends/by-idempotency-key",
            get(send_by_key),
        )
        .api_route("/v1/accounts/{a}/sends/{id}/cancel", post(cancel_send))
        .api_route("/v1/accounts/{a}/threads/{id}", get(thread))
        .api_route("/v1/accounts/{a}/contacts/{id}", get(contact))
        .api_route(
            "/v1/accounts/{a}/contacts/{id}/refresh",
            post(refresh_contact),
        )
        .api_route(
            "/v1/accounts/{a}/avatars/{id}/refresh",
            post(refresh_avatar),
        )
        .api_route("/v1/accounts/{a}/contact-sync", post(sync_contacts))
        .merge(downloads::routes())
}
async fn recall_message(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeRecallRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    if input
        .server_id
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
        .is_none_or(|value| value.to_string() != input.server_id)
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_recall_server_id",
        ));
    }
    let operation = app
        .core
        .recall_message(&a, &id, &input.server_id, key)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
}
async fn account_settings(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<wechat_store::AccountSettings>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.store.account_settings(&a)?))
}
async fn account_storage(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<wechat_store::StorageUsage>> {
    c.require(Some(&a), "read")?;
    let store = app.core.store.clone();
    work(move || {
        let snapshot = store.read_snapshot(&a)?;
        snapshot.storage_usage(&a)
    })
    .await
    .map(Json)
}
async fn update_settings(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<wechat_store::AccountSettings>,
) -> ApiResult<Json<wechat_store::AccountSettings>> {
    c.require(Some(&a), "media")?;
    let _guard = app.core.lock_account(&a).await?;
    app.core.store.set_account_settings(&a, &input)?;
    let event = wechat_store::AccountSettingsUpdatedEvent {
        account_id: a.clone(),
        settings: input,
    };
    app.core.store.append_event(&a, &event)?;
    Ok(Json(app.core.store.account_settings(&a)?))
}
pub(super) async fn update_account(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<UpdateAccountRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    if let Some(alias) = input.alias {
        app.core.store.set_account_alias(&a, &alias)?;
    }
    if let Some(enabled) = input.auto_connect {
        app.core
            .store
            .put_runtime(&a, "auto-connect", if enabled { b"1" } else { b"0" })?;
    }
    Ok(Json(app.core.account_status(&a)?))
}
/// Request to change an account.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct UpdateAccountRequest {
    /// The new alias.
    alias: Option<String>,
    /// Whether the account connects automatically when the daemon starts.
    auto_connect: Option<bool>,
}
async fn capabilities(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    app.core.store.account(&a)?;
    if app.core.upstream_kind() == wechat_core::upstream::UpstreamKind::Simulator {
        return Ok(Json(json!({
            "nativeRuntime": true,
            "upstream": "simulator",
            "officialBinaryRequired": false,
            "stickers": false,
            "contactCardSend": true,
            "locationSend": true,
            "groupNoteSend": true,
            "messageForward": true,
            "messageDownload": true,
            "textMentions": true,
            "inlineTextMentions": true,
            "quotedTextSend": true,
            "quotedTextSendScopes": ["read", "send"],
            "quotedTextSendLiveValidated": false,
            "quotedPartialTextSend": true,
            // Covers quoted image, video, voice, media_batch, and sticker sends.
            "quotedMediaSend": true,
            "quotedMediaSendScopes": ["read", "send"],
            "mediaUploadMaxBytes": wechat_core::MediaKind::Image.max_source_bytes(),
            "mediaSendMaxBytes": {
                "file": wechat_core::MediaKind::Image.max_source_bytes(),
                "image": wechat_core::MediaKind::Image.max_source_bytes(),
                "voice": wechat_core::MediaKind::Image.max_source_bytes(),
                "video": wechat_core::MediaKind::Image.max_source_bytes(),
            },
            "groupMutations": [
                "create",
                "rename",
                "leave",
                "add_members",
                "remove_members",
                "my_name",
                "remark",
                "save_to_contacts",
                "set_announcement",
                "clear_announcement"
            ],
            "groupQrCode": true,
            "groupMutationScope": "admin",
            "groupCreateMinSelectedMembers": 2,
            "groupMutationMaxSelectedMembers": 40,
            "threadNotificationTargets": ["direct", "group"],
            "threadPinningTargets": ["direct", "group"],
            "threadPinningScope": "admin",
            "typingIndicator": true,
            "typingIndicatorTargets": ["direct"],
            "incomingGroupUpdates": "partial",
            "mediaKinds": ["image", "file", "video", "voice"],
            "downloadQualities": ["best", "thumbnail", "standard", "original", "normal", "encoded"],
            "logout": true,
            "savedDeviceLogin": true,
            "profileKeysConfigured": app.core.store.keys_file(&a)?.is_some(),
        })));
    }
    Ok(Json(json!({
        "nativeRuntime": true,
        "officialBinaryRequired": false,
        "stickers": true,
        "contactCardSend": true,
        "locationSend": true,
        "groupNoteSend": true,
        "messageForward": true,
        "messageDownload": true,
        "textMentions": true,
        "inlineTextMentions": true,
        "quotedTextSend": true,
        "quotedTextSendScopes": ["read", "send"],
        "quotedTextSendLiveValidated": false,
        "quotedPartialTextSend": true,
        // Covers quoted image, video, voice, media_batch, and sticker sends.
        "quotedMediaSend": true,
        "quotedMediaSendScopes": ["read", "send"],
        "mediaUploadMaxBytes": wechat_core::MAX_SOURCE_BYTES,
        "mediaSendMaxBytes": media_send_max_bytes(),
        "mediaKinds": ["image", "file", "video", "voice"],
        "downloadQualities": ["best", "thumbnail", "standard", "original", "normal", "encoded"],
        "logout": true,
        "savedDeviceLogin": true,
        "profileKeysConfigured": app.core.store.keys_file(&a)?.is_some(),
        "groupMutations": [
            "create",
            "rename",
            "leave",
            "add_members",
            "remove_members",
            "my_name",
            "remark",
            "save_to_contacts",
            "set_announcement",
            "clear_announcement"
        ],
        "groupQrCode": true,
        "groupMutationScope": "admin",
        "groupCreateMinSelectedMembers": 2,
        "groupMutationMaxSelectedMembers": 40,
        "threadNotificationTargets": ["direct", "group"],
        "threadPinningTargets": ["direct", "group"],
        "threadPinningScope": "admin",
        "typingIndicator": true,
        "typingIndicatorTargets": ["direct"],
        "incomingGroupUpdates": "partial",
    })))
}
fn media_send_max_bytes() -> Value {
    use wechat_core::MediaKind;
    json!({
        "file": MediaKind::File.max_source_bytes(),
        "image": MediaKind::Image.max_source_bytes(),
        "video": MediaKind::Video.max_source_bytes(),
        "voice": MediaKind::Voice.max_source_bytes(),
    })
}
async fn connect(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "login")?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(app.core.connect(&a).await?).map_err(anyhow::Error::from)?),
    ))
}
async fn logout(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "login")?;
    let key = idempotency_key(&headers)?;
    let op = app.core.logout(&a, key).await?;
    app.media_tickets.clear_account(&a);
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(op).map_err(anyhow::Error::from)?),
    ))
}
async fn forget(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeForgetRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "login")?;
    if !input.confirm {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirmation_required",
        ));
    }
    let key = idempotency_key(&headers)?;
    let op = app.core.forget_credentials(&a, key).await?;
    app.media_tickets.clear_account(&a);
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(op).map_err(anyhow::Error::from)?),
    ))
}
/// Options for finding a send by its idempotency key.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SendKeyQuery {
    /// The `Idempotency-Key` the send was submitted with, up to 200 characters.
    key: String,
}
async fn send_by_key(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<SendKeyQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "send")?;
    if q.key.is_empty() || q.key.len() > 200 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_idempotency_key",
        ));
    }
    let core = app.core.clone();
    let key = q.key;
    let value = super::work(move || match core.store.find_send_by_key(&a, &key)? {
        Some(send) => Ok(serde_json::to_value(send)?),
        None => Ok(serde_json::to_value(core.media(&a).job_by_key(&key)?)?),
    })
    .await?;
    Ok(Json(value))
}
async fn cancel_send(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "send")?;
    let result = match app.core.store.send(&a, &id) {
        Ok(_) => serde_json::to_value(app.core.store.cancel_send(&a, &id)?),
        Err(_) => serde_json::to_value(app.core.media(&a).cancel_job(&id)?),
    };
    Ok(Json(result.map_err(anyhow::Error::from)?))
}
async fn thread(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let value = app
        .core
        .read(&a.clone(), move |core| {
            core.catalog_item(&a, "threads", &id)
        })
        .await
        .map_err(ApiError::from)?;
    checked::<contracts::NativeThread>(value)
}
async fn contact(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    checked::<contracts::NativeContact>(app.core.contact_account(&a).get(&id).await?)
}
/// The 202 response of a started metadata operation.
pub(crate) fn started(op: wechat_store::Operation) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(op).map_err(anyhow::Error::from)?),
    ))
}
async fn refresh_contact(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    started(app.core.contact_account(&a).refresh(id)?)
}
/// Optional group context for an OpenIM member's avatar lookup.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RefreshAvatarRequest {
    /// Group containing this known member, when context is required by WeChat.
    room_id: Option<String>,
}
impl RefreshAvatarRequest {
    fn from_body(body: &[u8]) -> std::result::Result<Self, serde_json::Error> {
        if body.is_empty() {
            Ok(Self::default())
        } else {
            serde_json::from_slice(body)
        }
    }
}
async fn refresh_avatar(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "media")?;
    let input = RefreshAvatarRequest::from_body(&body)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_avatar_request"))?;
    // Starting a metadata operation needs the read scope as well.
    c.require(Some(&a), "read")?;
    started(
        app.core
            .contact_account(&a)
            .refresh_avatar(id, input.room_id)?,
    )
}
async fn sync_contacts(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "read")?;
    started(app.core.contact_account(&a).sync(10)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn capabilities_distinguish_staging_from_each_send_kind() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core, token);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/accounts/one/capabilities")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body["mediaUploadMaxBytes"], 536_870_912);
        assert_eq!(body["quotedTextSend"], true);
        assert_eq!(body["quotedTextSendScopes"], json!(["read", "send"]));
        assert_eq!(body["quotedTextSendLiveValidated"], false);
        assert_eq!(body["quotedMediaSend"], true);
        assert_eq!(body["quotedMediaSendScopes"], json!(["read", "send"]));
        assert_eq!(body["textMentions"], true);
        assert_eq!(body["inlineTextMentions"], true);
        assert_eq!(body["mediaSendMaxBytes"]["file"], 536_870_912);
        assert_eq!(body["mediaSendMaxBytes"]["video"], 536_870_912);
        for kind in ["image", "voice"] {
            assert_eq!(body["mediaSendMaxBytes"][kind], 26_214_383);
        }
        assert!(body["mediaSendMaxBytes"].get("sticker").is_none());
    }

    /// A recall submitted while the daemon shuts down is refused before it is
    /// admitted, as unavailable, so the caller can send it again.
    #[tokio::test]
    async fn a_recall_during_shutdown_reports_service_stopping() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        core.shutdown();
        let token = "0123456789abcdef0123456789abcdef";
        let response = crate::router(core, token)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/accounts/one/messages/msg_1/recall")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .header("idempotency-key", "key")
                    .body(Body::from(json!({"serverId":"123"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(body, json!({"error":{"code":"service_stopping"}}));
    }

    async fn get_send_by_key(
        app: axum::Router,
        token: &str,
        account: &str,
        key: &str,
    ) -> (StatusCode, Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/v1/accounts/{account}/sends/by-idempotency-key?key={key}"
                    ))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body: Value =
            serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        (status, body)
    }

    fn settle_retention(store: &Store, account: &str, now: i64) {
        loop {
            let step = store.retention_step(account, now, 0).unwrap();
            if !step.more {
                break;
            }
        }
    }

    #[tokio::test]
    async fn send_by_key_preserves_expired_text_key_and_falls_through_only_when_absent() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();

        let (retired_text, _) = store
            .create_send("one", "retired-text", "filehelper", "h1", b"sealed", "c1")
            .unwrap();
        store.cancel_send("one", &retired_text.id).unwrap();

        let (retired_media, _) = store
            .create_media_job(
                "one",
                "job_retired",
                "send:retired-media",
                &"1".repeat(64),
                "send",
                &json!({}),
                b"plan",
            )
            .unwrap();
        store.cancel_media_job("one", &retired_media.id).unwrap();

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        settle_retention(&store, "one", now + 91 * 86_400);

        let (live_text, _) = store
            .create_send("one", "live-text", "filehelper", "h2", b"sealed", "c2")
            .unwrap();
        let (live_media, _) = store
            .create_media_job(
                "one",
                "job_live",
                "send:live-media",
                &"2".repeat(64),
                "send",
                &json!({}),
                b"plan",
            )
            .unwrap();

        let token = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core, token);

        let (status, body) = get_send_by_key(app.clone(), token, "one", "retired-text").await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["code"], "idempotency_key_expired");

        let (status, body) = get_send_by_key(app.clone(), token, "one", "retired-media").await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["code"], "idempotency_key_expired");

        let (status, body) = get_send_by_key(app.clone(), token, "one", "live-text").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], live_text.id);

        let (status, body) = get_send_by_key(app.clone(), token, "one", "live-media").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], live_media.id);

        let (status, body) = get_send_by_key(app.clone(), token, "one", "never-sent").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["code"], "not_found");

        let (status, body) = get_send_by_key(app, token, "missing", "never-sent").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"]["code"], "account_not_found");
    }

    #[tokio::test]
    async fn send_by_key_returns_other_store_errors_as_they_are() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let store = Arc::new(Store::open(&data_dir).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        drop(core);
        drop(store);

        let control_db = data_dir
            .join("accounts")
            .join("one")
            .join("agent")
            .join("control.sqlite");
        assert!(control_db.exists());

        let store = Arc::new(Store::open(&data_dir).unwrap());
        let core = Core::new(store, None).unwrap();
        std::fs::write(&control_db, b"corrupted sqlite bytes").unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        let (status, body) =
            get_send_by_key(crate::router(core, token), token, "one", "any-key").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert_ne!(body["error"]["code"], "not_found");
    }
}
