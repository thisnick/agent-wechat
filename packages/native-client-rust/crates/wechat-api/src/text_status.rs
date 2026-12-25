//! Logged-in account 24-hour personal text status routes:
//! live status readback, idempotent publish, clear, and active icon catalog.
use super::*;
#[cfg(test)]
use crate::http_route_table::{Body, Idempotency, Route, Scope};
use wechat_core::{
    OwnTextStatus, OwnTextStatusClearResult, OwnTextStatusView, SetOwnTextStatusInput,
    TextStatusIconCatalog,
};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route(
            "/v1/accounts/{a}/profile/status",
            get(get_status).put(put_status).delete(delete_status),
        )
        .api_route("/v1/accounts/{a}/profile/status/icons", get(get_icons))
}

/// Interface listing rows for the personal text-status routes.
#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/status",
        id: "ownTextStatus",
        tag: "profile",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("OwnTextStatusView"),
        status: 200,
        sdk: &[("response", "OwnTextStatusView")],
        summary: "Read the logged-in account's currently active 24-hour personal text status live from WeChat.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/profile/status",
        id: "setOwnTextStatus",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::Required,
        request: Body::Type("SetOwnTextStatusInput"),
        query: Body::None,
        response: Body::Type("OwnTextStatus"),
        status: 200,
        sdk: &[
            ("request", "SetOwnTextStatusInput"),
            ("response", "OwnTextStatus"),
        ],
        summary: "Publish or replace the logged-in account's 24-hour personal text status with an explicit visibility audience. Requires Idempotency-Key; an encrypted publish receipt is kept for 7 days so retries never publish twice.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/profile/status",
        id: "clearOwnTextStatus",
        tag: "profile",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("OwnTextStatusClearResult"),
        status: 200,
        sdk: &[("response", "OwnTextStatusClearResult")],
        summary: "End the logged-in account's currently active 24-hour personal text status. Repeating when no status is active is a harmless no-op, so it takes no Idempotency-Key.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/profile/status/icons",
        id: "textStatusIcons",
        tag: "profile",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Body::None,
        query: Body::None,
        response: Body::Type("TextStatusIconCatalog"),
        status: 200,
        sdk: &[("response", "TextStatusIconCatalog")],
        summary: "Fetch the live catalog of active personal text-status icons grouped by category from WeChat.",
    },
];

async fn get_status(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<OwnTextStatusView>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.own_text_status(&a).await?))
}

async fn put_status(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<SetOwnTextStatusInput>,
) -> ApiResult<Json<OwnTextStatus>> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    Ok(Json(app.core.set_own_text_status(&a, key, &input).await?))
}

async fn delete_status(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<OwnTextStatusClearResult>> {
    c.require(Some(&a), "admin")?;
    Ok(Json(app.core.clear_own_text_status(&a).await?))
}

async fn get_icons(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
) -> ApiResult<Json<TextStatusIconCatalog>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.text_status_icons(&a).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    #[tokio::test]
    async fn text_status_routes_enforce_scopes_idempotency_and_validation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(Core::new(store, None).unwrap(), owner);
        let send =
            async |token: &str, method: &str, path: &str, key: Option<&str>, body: String| {
                let mut req = axum::http::Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json");
                if let Some(k) = key {
                    req = req.header("idempotency-key", k);
                }
                let response: axum::response::Response = app
                    .clone()
                    .oneshot(req.body(Body::from(body)).unwrap())
                    .await
                    .unwrap();
                let status = response.status().as_u16();
                let bytes = to_bytes(response.into_body(), 65_536).await.unwrap();
                let json: Value = serde_json::from_slice(&bytes).unwrap_or_default();
                (status, json)
            };

        let issue = r#"{"name":"reader","accounts":["one"],"scopes":["read"]}"#;
        let (_, issued) = send(owner, "POST", "/v1/tokens", None, issue.into()).await;
        let reader = issued["token"].as_str().unwrap();

        let status_path = "/v1/accounts/one/profile/status";
        let icons_path = "/v1/accounts/one/profile/status/icons";
        let valid_body = json!({
            "iconId": "1011",
            "text": "test",
            "visibility": { "kind": "only_me" }
        })
        .to_string();
        let invalid_body = json!({
            "iconId": "1011",
            "text": "test",
            "visibility": { "kind": "visible_to", "users": [], "labelIds": [] }
        })
        .to_string();

        // Read-only token cannot mutate status.
        for (method, key, body) in [
            ("PUT", Some("k1"), valid_body.clone()),
            ("DELETE", None, String::new()),
        ] {
            let (st, res) = send(reader, method, status_path, key, body).await;
            assert_eq!(
                (st, res["error"]["code"].as_str()),
                (403, Some("forbidden"))
            );
        }

        // PUT requires Idempotency-Key.
        let (st, res) = send(owner, "PUT", status_path, None, valid_body.clone()).await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (400, Some("idempotency_key_required"))
        );

        // Validation errors return 400 invalid_text_status before auth/network.
        let (st, res) = send(owner, "PUT", status_path, Some("k2"), invalid_body).await;
        assert_eq!(
            (st, res["error"]["code"].as_str()),
            (400, Some("invalid_text_status"))
        );

        // Signed-out account returns 409 auth_required on all 4 routes.
        for (token, method, path, key, body) in [
            (reader, "GET", status_path, None, String::new()),
            (reader, "GET", icons_path, None, String::new()),
            (owner, "PUT", status_path, Some("k3"), valid_body),
            (owner, "DELETE", status_path, None, String::new()),
        ] {
            let (st, res) = send(token, method, path, key, body).await;
            assert_eq!(
                (st, res["error"]["code"].as_str()),
                (409, Some("auth_required")),
                "{method} {path} {res}"
            );
        }
    }
}
