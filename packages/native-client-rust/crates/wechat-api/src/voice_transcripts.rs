//! The text of a voice note, from WeChat's own transcription.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};

pub(super) fn routes() -> Router<App> {
    Router::new().api_route(
        "/v1/accounts/{a}/messages/{id}/transcript",
        post(transcribe),
    )
}

/// Interface listing rows for the routes above.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/messages/{id}/transcript",
        id: "transcribeMessage",
        tag: "messages",
        scope: Scope::All(&["read", "media"]),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("MessageTranscript"),
        status: 200,
        sdk: &[("response", "MessageTranscript")],
        summary: "Turn a voice note into text with WeChat's own transcription. The daemon downloads the note if needed, sends its audio to WeChat, waits up to a minute for the text and saves it with the message. A text that is already saved is returned without asking WeChat. The status is `failed` when no speech was heard.",
    },
];

async fn transcribe(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageTranscript>> {
    // The daemon may have to download the note.
    c.require(Some(&a), "read")?;
    c.require(Some(&a), "media")?;
    Ok(Json(app.core.transcribe_voice(&a, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    #[tokio::test]
    async fn transcribing_needs_a_signed_in_account_and_read_and_media_scopes() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(Core::new(store, None).unwrap(), owner);
        let issue = async |scope: &str| {
            let body = json!({"name":"one-scope","accounts":["one"],"scopes":[scope]});
            let request = axum::http::Request::post("/v1/tokens")
                .header("authorization", format!("Bearer {owner}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            let issued = app.clone().oneshot(request).await.unwrap();
            let issued = to_bytes(issued.into_body(), 65_536).await.unwrap();
            let issued: Value = serde_json::from_slice(&issued).unwrap();
            issued["token"].as_str().unwrap().to_owned()
        };
        let (read_only, media_only) = (issue("read").await, issue("media").await);
        let request = |token: &str, id: &str| {
            axum::http::Request::post(format!("/v1/accounts/one/messages/{id}/transcript"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap()
        };
        let id = "msg_eyJkYXRhYmFzZSI6Im1lc3NhZ2VfMC5kYiIsInRhYmxlIjoiTXNnX2EiLCJsb2NhbElkIjoiMSJ9";
        for (token, id, status, code) in [
            (read_only.as_str(), id, 403, "forbidden"),
            (media_only.as_str(), id, 403, "forbidden"),
            (owner, "not-an-id", 400, "invalid_request"),
            (owner, id, 409, "auth_required"),
        ] {
            let response = app.clone().oneshot(request(token, id)).await.unwrap();
            let got = response.status().as_u16();
            let body = to_bytes(response.into_body(), 65_536).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                (got, body["error"]["code"].as_str()),
                (status, Some(code)),
                "{body}"
            );
        }
    }
}
