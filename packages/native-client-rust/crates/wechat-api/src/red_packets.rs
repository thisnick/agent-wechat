//! Ordinary red packets (`49/2001`, `sceneid=1002`): inspect cover or receipt
//! details, and open a red packet through the message that carries it.
use super::*;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/messages/{id}/red-packet", get(inspect))
        .api_route("/v1/accounts/{a}/messages/{id}/red-packet/open", post(open))
}

async fn inspect(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(query): Query<wechat_core::RedPacketQuery>,
) -> ApiResult<Json<wechat_core::RedPacketView>> {
    c.require(Some(&a), "read")?;
    let result = app.core.inspect_red_packet(&a, &id, query).await?;
    Ok(Json(result))
}

async fn open(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::RedPacketOpenResult>> {
    c.require(Some(&a), "admin")?;
    let result = app.core.open_red_packet(&a, &id).await?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn red_packet_routes_enforce_scopes_and_validate_query() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        let app = crate::router(core, owner);

        // Issue a read-only token: GET passes scope (fails later on auth_required), POST returns 403.
        let issued = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/tokens")
                    .header("authorization", format!("Bearer {owner}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"name":"reader","accounts":["one"],"scopes":["read"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(issued.status(), StatusCode::OK);
        let read_token: Value =
            serde_json::from_slice(&issued.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let read_token = read_token["token"].as_str().unwrap().to_owned();

        let open_forbidden = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/accounts/one/messages/invalid/red-packet/open")
                    .header("authorization", format!("Bearer {read_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(open_forbidden.status(), StatusCode::FORBIDDEN);

        // Invalid pagination (offset without beforeTimestamp) returns 400.
        let bad_query = app
            .oneshot(
                Request::builder()
                    .uri("/v1/accounts/one/messages/bXNnXzE6TXNnXzE6MQ/red-packet?offset=11")
                    .header("authorization", format!("Bearer {read_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_query.status(), StatusCode::BAD_REQUEST);
    }
}
