//! Sending or clearing a 1:1 typing or voice-recording indicator.
use super::*;
use wechat_core::{TypingSendRequest, TypingUpdate};

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(
        "/v1/accounts/{a}/threads/{id}/typing",
        axum::routing::put(set_typing),
    )
}

/// `PUT /v1/accounts/{a}/threads/{id}/typing`: best-effort typing or
/// voice-recording indicator for a 1:1 personal chat.
async fn set_typing(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<TypingSendRequest>,
) -> ApiResult<Json<TypingUpdate>> {
    c.require(Some(&a), "send")?;
    let update = app.core.set_typing(&a, &id, input).await?;
    Ok(Json(update))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;

    const OWNER: &str = "0123456789abcdef0123456789abcdef";

    fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let app = crate::router(core.clone(), OWNER);
        (temp, core, app)
    }

    async fn put_typing(
        app: &Router,
        token: &str,
        thread: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method("PUT")
            .uri(format!("/v1/accounts/one/threads/{thread}/typing"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn typing_route_enforces_scope_auth_and_thread_filtering() {
        let (_dir, core, app) = setup();
        let read_only = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        core.store
            .issue_token(
                "read-only",
                &format!("{:x}", Sha256::digest(read_only.as_bytes())),
                &["one".into()],
                &["read".into()],
                None,
            )
            .unwrap();

        let (status, _) = put_typing(&app, read_only, "wxid_peer", json!({"active": true})).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Unauthenticated account returns 409 auth_required.
        let (status, body) = put_typing(&app, OWNER, "wxid_peer", json!({"active": true})).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "auth_required");

        // Sign in (without active push long-link): group returns unsupported_thread,
        // direct personal chat returns disconnected (best-effort 200).
        let _ = crate::test_accounts::profile(&core);
        crate::test_accounts::sign_in(&core);

        let (status, body) =
            put_typing(&app, OWNER, "room%40chatroom", json!({"active": true})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({
                "threadId": "room@chatroom",
                "active": true,
                "mode": "typing",
                "delivered": false,
                "status": "unsupported_thread",
            })
        );

        let (status, body) = put_typing(
            &app,
            OWNER,
            "wxid_peer_001",
            json!({"active": false, "mode": "recording"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({
                "threadId": "wxid_peer_001",
                "active": false,
                "mode": "recording",
                "delivered": false,
                "status": "disconnected",
            })
        );
    }
}
