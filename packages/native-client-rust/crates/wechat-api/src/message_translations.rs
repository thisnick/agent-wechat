//! A message's text in another language, from WeChat's own translation.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(
        "/v1/accounts/{a}/messages/{id}/translation",
        post(translate).delete(clear),
    )
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/messages/{id}/translation",
        id: "translateMessage",
        tag: "messages",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::Type("MessageTranslationRequest"),
        query: Body::None,
        response: Body::Type("MessageTranslation"),
        status: 200,
        sdk: &[("response", "MessageTranslation")],
        summary: "Translate a text message, the reply text of a quote, or the saved transcript of a voice note with WeChat's own translation. The text is sent to WeChat, and the translation is saved with the message in place of the one it had. One that is already saved in the wanted language is returned without asking WeChat.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/messages/{id}/translation",
        id: "clearMessageTranslation",
        tag: "messages",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("MessageTranslationRemoval"),
        status: 200,
        sdk: &[("response", "MessageTranslationRemoval")],
        summary: "Remove the translation saved with a message. Removing none is no error.",
    },
];

async fn translate(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(request): Json<wechat_core::MessageTranslationRequest>,
) -> ApiResult<Json<wechat_core::MessageTranslation>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.translate_message(&a, &id, &request).await?))
}

async fn clear(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageTranslationRemoval>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.clear_message_translation(&a, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    #[tokio::test]
    async fn translating_needs_read_scope_a_language_and_a_signed_in_account() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(Core::new(store, None).unwrap(), owner);
        let post = |token: &str, path: &str, body: &'static str| {
            axum::http::Request::post(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap()
        };
        let send = async |request: axum::http::Request<Body>| {
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            let body = to_bytes(response.into_body(), 65_536).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            (status, body)
        };
        let issue = r#"{"name":"sender","accounts":["one"],"scopes":["send"]}"#;
        let (_, issued) = send(post(owner, "/v1/tokens", issue)).await;
        let send_only = issued["token"].as_str().unwrap();
        let path = "/v1/accounts/one/messages/msg_eyJkYXRhYmFzZSI6Im1lc3NhZ2VfMC5kYiIsInRhYmxlIjoiTXNnX2EiLCJsb2NhbElkIjoiMSJ9/translation";
        for (token, body, status, code) in [
            (send_only, r#"{"to":"en"}"#, 403, "forbidden"),
            (owner, r#"{"to":"x"}"#, 400, "invalid_translation_language"),
            (owner, r#"{"to":"en"}"#, 409, "auth_required"),
        ] {
            let (got, body) = send(post(token, path, body)).await;
            let error = body["error"]["code"].as_str();
            assert_eq!((got, error), (status, Some(code)), "{body}");
        }
        let (status, _) = send(post(owner, path, r#"{"to":"en","web":true}"#)).await;
        assert!((400..500).contains(&status));
        // This account has no profile to remove a translation from.
        for (token, status, code) in [
            (send_only, 403, "forbidden"),
            (owner, 409, "profile_keys_missing"),
        ] {
            let mut request = post(token, path, "");
            *request.method_mut() = axum::http::Method::DELETE;
            let (got, body) = send(request).await;
            let error = body["error"]["code"].as_str();
            assert_eq!((got, error), (status, Some(code)), "{body}");
        }
    }
}
