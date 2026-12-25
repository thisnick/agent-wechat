//! Reading the Official Account article a saved message, favorite or Moments post links to.
use super::*;
use wechat_error::codes;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/messages/{id}/article", get(article))
        .api_route(
            "/v1/accounts/{a}/favorites/{id}/article",
            get(favorite_article),
        )
        .api_route("/v1/accounts/{a}/moments/{id}/article", get(moment_article))
}

/// Query parameters for reading an article linked from a saved message.
#[derive(Clone, Debug, Default, Deserialize, Serialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MessageArticleQuery {
    /// Zero-based index of the article to read in a multi-article Official Account push (default 0, the cover article).
    #[serde(default)]
    #[ts(optional)]
    pub item: Option<u32>,
}

pub(crate) fn declarations() -> [String; 6] {
    use ts_rs::TS;
    [
        MessageArticleQuery::decl(),
        wechat_core::ArticleUnavailableReason::decl(),
        wechat_core::ArticleMediaKind::decl(),
        wechat_core::ArticleMediaSourceKind::decl(),
        wechat_core::ArticleMedia::decl(),
        wechat_core::MessageArticle::decl(),
    ]
}

async fn article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Query(query): Query<MessageArticleQuery>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    Ok(Json(
        app.core
            .message_article_item(&a, &id, query.item.unwrap_or(0) as usize)
            .await?,
    ))
}

async fn favorite_article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    let id = crate::favorites::path_id(&id, codes::FAVORITE_NOT_FOUND)?;
    Ok(Json(app.core.favorite_article(&a, id).await?))
}

async fn moment_article(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<wechat_core::MessageArticle>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.moment_article(&a, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tower::ServiceExt;
    use wechat_core::upstream::{Upstream, UpstreamKind};
    use wechat_protocol::transport::{
        HttpRequest, HttpResponse, HttpTransport, TransportError, TransportFuture,
    };
    use wechat_protocol::webview_a8key::{
        A8KeyRoute, WebA8KeyRequest, WebA8KeyResponse, WebHttpHeader,
    };
    use wechat_protocol::AccountState;

    const OWNER: &str = "owner-token-0123456789abcdef0123456789abcdef";
    const LINK: &str = "https://mp.weixin.qq.com/s?__biz=synthetic&mid=1&idx=1&sn=abc";

    #[derive(Default)]
    struct MockWeb {
        responses: Mutex<VecDeque<Result<HttpResponse>>>,
    }

    struct MockHttp(Arc<MockWeb>);
    impl HttpTransport for MockHttp {
        fn send<'a>(&'a self, _request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
            Box::pin(async move {
                self.0
                    .responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Err(anyhow::anyhow!("no mock response queued")))
            })
        }
    }

    struct MockUpstream(Arc<MockWeb>);
    impl Upstream for MockUpstream {
        fn kind(&self) -> UpstreamKind {
            UpstreamKind::Native
        }
        fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
            Some(Arc::new(MockHttp(self.0.clone())))
        }
        fn resolve_web_a8key(
            &self,
            _: &mut AccountState,
            request: &WebA8KeyRequest,
        ) -> Result<WebA8KeyResponse> {
            Ok(WebA8KeyResponse {
                route: A8KeyRoute::Mp,
                full_url: Some(format!("{}&key=signed-secret", request.url)),
                http_headers: vec![WebHttpHeader {
                    name: "exportkey".into(),
                    value: "header-secret".into(),
                }],
                action_code: 7,
                share_url: None,
            })
        }
    }

    async fn get_json(app: &Router, uri: &str) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .method("GET")
            .uri(uri)
            .header("authorization", format!("Bearer {OWNER}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        (status, body)
    }

    fn setup_article_router() -> (tempfile::TempDir, Arc<MockWeb>, Router, u32) {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let web = Arc::new(MockWeb::default());
        let core =
            Core::with_upstream(store.clone(), None, Arc::new(MockUpstream(web.clone()))).unwrap();
        let (location, keys) = crate::test_accounts::profile(&core);
        crate::test_accounts::sign_in(&core);
        let state_bytes = store.runtime("one", "account-state").unwrap().unwrap();
        store
            .save_accepted_authorization("one", &state_bytes)
            .unwrap();
        let options = wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "article-api-test".into(),
        };
        let item = wechat_profile::FavoriteItemChange {
            id: 42,
            item_type: 5,
            flag: 0,
            update_time: 10,
            update_seq: 10,
        };
        wechat_profile::apply_favorite_item_page(&location, &keys, &[item], b"i", &options)
            .unwrap();
        let escaped = LINK.replace('&', "&amp;");
        let detail = wechat_profile::FavoriteDetail {
            id: 42,
            flag: 0,
            update_time: 10,
            update_seq: 10,
            edit_count: 1,
            xml: format!(
                "<favitem type=\"5\"><weburlitem><pagetitle>Card</pagetitle>\
                 <clean_url>{escaped}</clean_url></weburlitem>\
                 <source sourcetype=\"1\"><link>{escaped}</link></source></favitem>"
            ),
        };
        wechat_profile::apply_favorite_details(&location, &keys, &[detail], &options).unwrap();
        let app = router(core, OWNER);
        (temporary, web, app, 42)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn article_route_returns_media_and_factual_unavailable_reasons_without_leaking_secrets() {
        let (_temporary, web, app, fav_id) = setup_article_router();
        let uri = format!("/v1/accounts/one/favorites/{fav_id}/article");

        // Media-only + image article returns structured `media`.
        web.responses.lock().unwrap().push_back(Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"<html><body><h1 id="activity-name">Clip</h1>
                <div id="js_content" style="visibility: hidden; opacity: 0;">
                    <img data-src="//img.example.invalid/a?wx_fmt=gif" />
                    <iframe class="video_iframe" data-src="https://v.example.invalid/player?vid=demo"></iframe>
                </div></body></html>"#
                .to_vec(),
        }));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["title"], "Clip");
        assert_eq!(
            body["media"],
            json!([
                {
                    "kind": "image",
                    "sourceKind": "direct",
                    "url": "https://img.example.invalid/a?wx_fmt=gif",
                    "format": "gif",
                },
                {
                    "kind": "video",
                    "sourceKind": "player",
                    "url": "https://v.example.invalid/player?vid=demo",
                    "mediaId": "demo",
                },
            ])
        );
        let serialized = serde_json::to_string(&body).unwrap();
        assert!(!serialized.contains("secret") && !serialized.contains("key="));

        // Non-200 HTTP status returns `http_status` + integer `upstreamStatus`.
        web.responses.lock().unwrap().push_back(Ok(HttpResponse {
            status: 404,
            headers: Vec::new(),
            body: b"<html>secret-body</html>".to_vec(),
        }));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "http_status",
                    "upstreamStatus": 404,
                }
            })
        );

        // Transport timeout returns `timeout` and drops sensitive URL/header context.
        web.responses
            .lock()
            .unwrap()
            .push_back(Err(anyhow::Error::new(TransportError::Timeout).context(
                "https://mp.weixin.qq.com/s?key=signed-secret exportkey=header-secret",
            )));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "timeout",
                }
            })
        );

        // Missing `#js_content` vs empty `#js_content`.
        web.responses.lock().unwrap().push_back(Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"<html><body>No body container</body></html>".to_vec(),
        }));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "body_missing",
                }
            })
        );

        web.responses.lock().unwrap().push_back(Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"<html><body><div id="js_content">  </div></body></html>"#.to_vec(),
        }));
        let (status, body) = get_json(&app, &uri).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            body,
            json!({
                "error": {
                    "code": "article_unavailable",
                    "reason": "body_empty",
                }
            })
        );
    }
}
