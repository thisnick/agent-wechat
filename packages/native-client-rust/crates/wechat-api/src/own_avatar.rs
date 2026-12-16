//! Admin-only profile picture routes for the signed-in account.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};

const MAX_BASE64: usize = Core::MAX_OWN_AVATAR_BYTES.div_ceil(3) * 4;

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(
        "/v1/accounts/{a}/profile/avatar",
        get(backup)
            .post(update)
            .layer(DefaultBodyLimit::max(MAX_BASE64 + 1024)),
    )
}

#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "getOwnAvatar",
        tag: "accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Bytes("application/octet-stream"),
        status: 200,
        sdk: &[],
        summary: "Fetch the signed-in account's large avatar from WeChat without changing the contact cache.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/profile/avatar",
        id: "setOwnAvatar",
        tag: "accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::Type("OwnAvatarRequest"),
        query: Body::None,
        response: Body::Type("OwnAvatarReceipt"),
        status: 200,
        sdk: &[],
        summary: "Update the signed-in account’s profile picture. Never retry an unconfirmed write.",
    },
];

async fn backup(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Response> {
    c.require(Some(&a), "admin")?;
    let bytes = app.core.own_avatar(&a).await?;
    Ok((
        [
            ("content-type", "application/octet-stream"),
            ("cache-control", "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// A profile picture update for the currently authenticated account.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum OwnAvatarRequest {
    /// Square JPEG in standard base64, up to 8 MiB decoded and 2560 pixels per edge.
    Jpeg(String),
    /// Square still PNG in standard base64, with the same limits.
    Png(String),
}

/// The server acknowledged every byte. Clients may still display a cached image.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub(crate) struct OwnAvatarReceipt {
    /// True when the server confirmed the final upload offset.
    accepted: bool,
}

async fn update(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<OwnAvatarRequest>,
) -> ApiResult<Json<OwnAvatarReceipt>> {
    c.require(Some(&a), "admin")?;
    let invalid = || ApiError::new(StatusCode::BAD_REQUEST, "invalid_avatar_request");
    let (encoded, png) = match input {
        OwnAvatarRequest::Jpeg(s) => (s, false),
        OwnAvatarRequest::Png(s) => (s, true),
    };
    if encoded.len() > MAX_BASE64 {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if bytes.starts_with(b"\x89PNG") != png || !Core::valid_own_avatar(&bytes) {
        return Err(invalid());
    }
    app.core.set_own_avatar(&a, bytes).await?;
    Ok(Json(OwnAvatarReceipt { accepted: true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn own_avatar_routes_reject_other_accounts_and_read_grants() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("db")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        let core = Core::new(store, None).unwrap();
        let router = router(core.clone(), "0123456789abcdef0123456789abcdef");
        for (role, account, token) in [
            ("read", "one", "a".repeat(32)),
            ("admin", "two", "b".repeat(32)),
        ] {
            core.store
                .issue_token(
                    role,
                    &format!("{:x}", Sha256::digest(token.as_bytes())),
                    &[account.into()],
                    &[role.into()],
                    None,
                )
                .unwrap();
            for method in ["GET", "POST"] {
                let req = Request::builder()
                    .method(method)
                    .uri("/v1/accounts/one/profile/avatar")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"jpeg":""}"#))
                    .unwrap();
                assert_eq!(
                    router.clone().oneshot(req).await.unwrap().status(),
                    StatusCode::FORBIDDEN
                );
            }
        }
    }

    #[tokio::test]
    async fn own_avatar_body_allows_hd_but_still_has_a_limit() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("db")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let router = router(core, "0123456789abcdef0123456789abcdef");
        for (len, expected) in [
            (239_236, StatusCode::BAD_REQUEST),
            (4_194_304, StatusCode::BAD_REQUEST),
            (8_388_608, StatusCode::BAD_REQUEST),
            (8_390_000, StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            // A valid-sized body reaches image validation. Zero-filled data is not a JPEG.
            let body = json!({"jpeg":STANDARD.encode(vec![0; len])});
            let req = Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/profile/avatar")
                .header("authorization", "Bearer 0123456789abcdef0123456789abcdef")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                expected
            );
        }
    }

    #[test]
    fn own_avatar_request_accepts_only_the_image() {
        assert!(serde_json::from_value::<OwnAvatarRequest>(json!({"jpeg":"aQ=="})).is_ok());
        assert!(serde_json::from_value::<OwnAvatarRequest>(json!({"png":"aQ=="})).is_ok());
        assert!(
            serde_json::from_value::<OwnAvatarRequest>(json!({"png":"aQ==","jpeg":"aQ=="}))
                .is_err()
        );
        assert!(serde_json::from_value::<OwnAvatarRequest>(
            json!({"jpeg":"aQ==","userName":"other"})
        )
        .is_err());
    }
}
