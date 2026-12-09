use super::*;
use wechat_store::Operation;
pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/search/contacts", post(search))
        .api_route("/v1/accounts/{a}/contact-requests", get(list).post(send))
        .api_route(
            "/v1/accounts/{a}/contact-requests/{id}",
            get(one).delete(delete),
        )
        .api_route(
            "/v1/accounts/{a}/contact-requests/{id}/accept",
            post(accept),
        )
        .api_route(
            "/v1/accounts/{a}/contacts/{id}",
            axum::routing::delete(remove).patch(update_contact),
        )
        .api_route(
            "/v1/accounts/{a}/contact-mutations/by-idempotency-key",
            get(by_key),
        )
}
async fn search(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<contracts::NativeContactSearchRequest>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let found = app
        .core
        .contact_account(&a)
        .search(&input.query, input.group_id.as_deref())
        .await?;
    checked::<contracts::NativeContactSearch>(found)
}
async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<contracts::NativeContactRequestQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let q = wechat_core::ContactRequestQuery {
        direction: q.direction,
        actionable: q.actionable,
        search: q.search,
        limit: q.limit,
        cursor: q.cursor,
    };
    let value = app.core.contact_account(&a).requests(q).await?;
    checked::<contracts::NativeContactRequestPage>(value)
}
async fn one(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "read")?;
    let value = app.core.contact_account(&a).request(&id).await?;
    checked::<contracts::NativeContactRequest>(value)
}
/// The 202 response for an admitted contact mutation.
pub(super) fn accepted(operation: Operation) -> ApiResult<(StatusCode, Json<Value>)> {
    Ok((
        StatusCode::ACCEPTED,
        checked::<contracts::NativeOperation>(
            serde_json::to_value(operation).map_err(anyhow::Error::from)?,
        )?,
    ))
}
async fn send(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeContactRequestSend>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    let privacy = input.privacy.map(privacy_settings);
    let contacts = app.core.contact_account(&a);
    accepted(
        contacts
            .send_request(key, input.recipient_ref, input.message, privacy)
            .await?,
    )
}
async fn accept(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeContactRequestAccept>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    let privacy = input.privacy.map(privacy_settings);
    let contacts = app.core.contact_account(&a);
    accepted(
        contacts
            .accept_request(key, id, input.expected_version, privacy)
            .await?,
    )
}
async fn delete(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeContactRequestVersion>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    let contacts = app.core.contact_account(&a);
    accepted(
        contacts
            .delete_request(key, id, input.expected_version)
            .await?,
    )
}
fn privacy_settings(
    input: contracts::NativeContactPrivacySettings,
) -> wechat_core::ContactPrivacySettings {
    wechat_core::ContactPrivacySettings {
        chats_only: input.chats_only,
        hide_my_posts: input.hide_my_posts,
        hide_their_posts: input.hide_their_posts,
    }
}
async fn update_contact(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<contracts::NativeContactUpdate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = optional_key(&headers)?;
    let update = wechat_core::ContactUpdate {
        privacy: input.privacy.map(privacy_settings),
        remark: input.remark,
        label_ids: input.label_ids,
        expected_version: input.expected_version,
    };
    accepted(
        app.core
            .contact_account(&a)
            .update(&key, &id, update)
            .await?,
    )
}
async fn remove(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = optional_key(&headers)?;
    accepted(app.core.contact_account(&a).remove(&key, id).await?)
}
/// Editing or removing a contact leaves the same state when repeated and
/// shows nothing to anyone else, so the Idempotency-Key is optional: with
/// one, a repeat returns the original operation; without one, each request
/// is its own attempt.
fn optional_key(headers: &HeaderMap) -> ApiResult<String> {
    if headers.contains_key("idempotency-key") {
        return Ok(idempotency_key(headers)?.to_owned());
    }
    Ok(format!("generated:{:032x}", rand::random::<u128>()))
}
async fn by_key(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(q): Query<ContactMutationKeyQuery>,
) -> ApiResult<Json<Value>> {
    c.require(Some(&a), "admin")?;
    let op = app
        .core
        .contact_account(&a)
        .mutation_by_key(&q.key)
        .await?
        .ok_or(ApiError(StatusCode::NOT_FOUND, "not_found"))?;
    checked::<contracts::NativeOperation>(serde_json::to_value(op).map_err(anyhow::Error::from)?)
}

/// Original key for inspecting a contact mutation.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ContactMutationKeyQuery {
    /// Original submitted idempotency key.
    key: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    #[tokio::test]
    async fn contact_mutations_require_account_admin_and_a_key_where_needed() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let token = "0123456789abcdef0123456789abcdef";
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
        store
            .issue_token(
                "reader",
                &format!("{:x}", Sha256::digest(read.as_bytes())),
                &["one".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        let app = crate::router(Core::new(store, None).unwrap(), token);
        for (method, path, body) in [
            (
                "POST",
                "contact-requests",
                json!({"recipientRef":"opaque","message":"hello"}),
            ),
            (
                "POST",
                "contact-requests/fr_peer/accept",
                json!({"expectedVersion":"current"}),
            ),
            (
                "DELETE",
                "contact-requests/fr_peer",
                json!({"expectedVersion":"current"}),
            ),
            ("DELETE", "contacts/peer", json!({})),
            (
                "PATCH",
                "contacts/peer",
                json!({"privacy":{"chatsOnly":true,"hideMyPosts":false,"hideTheirPosts":false},"expectedVersion":"current"}),
            ),
        ] {
            // Editing or removing a contact takes an optional key.
            let key_required = path != "contacts/peer";
            for (bearer, key, status) in [
                (&read, Some("key"), StatusCode::FORBIDDEN),
                (&token.to_string(), None, StatusCode::BAD_REQUEST),
            ] {
                if key.is_none() && !key_required {
                    continue;
                }
                let mut request = Request::builder()
                    .method(method)
                    .uri(format!("/v1/accounts/one/{path}"))
                    .header("authorization", format!("Bearer {bearer}"))
                    .header("content-type", "application/json");
                if let Some(key) = key {
                    request = request.header("idempotency-key", key);
                }
                let response = app
                    .clone()
                    .oneshot(request.body(Body::from(body.to_string())).unwrap())
                    .await
                    .unwrap();
                assert_eq!(response.status(), status, "{method} {path}");
            }
        }
    }
    /// A change submitted while the daemon shuts down is refused before it is
    /// admitted, as unavailable, so the caller can send it again.
    #[tokio::test]
    async fn every_contact_change_during_shutdown_reports_service_stopping() {
        use http_body_util::BodyExt;
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        core.shutdown();
        let token = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core, token);
        for (method, path, body) in [
            (
                "POST",
                "contact-requests",
                json!({"recipientRef":"opaque","message":"hello"}),
            ),
            (
                "POST",
                "contact-requests/fr_peer/accept",
                json!({"expectedVersion":"current"}),
            ),
            (
                "DELETE",
                "contact-requests/fr_peer",
                json!({"expectedVersion":"current"}),
            ),
            ("DELETE", "contacts/peer", json!({})),
            (
                "PATCH",
                "contacts/peer",
                json!({"remark":"Friend","expectedVersion":"current"}),
            ),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(format!("/v1/accounts/one/{path}"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", "key")
                .body(Body::from(body.to_string()))
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                (status, body),
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({"error":{"code":"service_stopping"}})
                ),
                "{method} {path}"
            );
        }
    }
    #[tokio::test]
    async fn privacy_reads_accept_read_scope_only_on_the_selected_account() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        store
            .issue_token(
                "reader",
                &format!("{:x}", Sha256::digest(read.as_bytes())),
                &["one".into()],
                &["read".into()],
                None,
            )
            .unwrap();
        let app = crate::router(
            Core::new(store, None).unwrap(),
            "0123456789abcdef0123456789abcdef",
        );
        for path in ["contacts", "contacts/peer"] {
            for (account, expected) in [("one", "profile_keys_missing"), ("two", "forbidden")] {
                let request = Request::builder()
                    .uri(format!("/v1/accounts/{account}/{path}"))
                    .header("authorization", format!("Bearer {read}"))
                    .body(Body::empty())
                    .unwrap();
                let response = app.clone().oneshot(request).await.unwrap();
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                let value: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(value["error"]["code"], expected, "{account}/{path}");
            }
        }
    }
}
