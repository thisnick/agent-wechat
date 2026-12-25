//! Reading followed Official Accounts, refreshing their public attributes and
//! reading their aggregated article feed.
use super::*;
#[cfg(test)]
use crate::http_route_types::{Body as Payload, Idempotency, Route, Scope};
use wechat_core::{
    FollowOfficialAccountRequest, OfficialAccount, OfficialAccountFeed, OfficialAccountFeedQuery,
    OfficialAccountList, OfficialAccountMenu, OfficialAccountMenuClickRequest,
    OfficialAccountNotices, OfficialAccountSearchRequest, OfficialAccountSearchResult,
    OfficialAccountStarRequest, OfficialAccountsQuery,
};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/official-accounts", get(list).post(follow))
        .api_route("/v1/accounts/{a}/official-accounts/feed", get(feed))
        .api_route("/v1/accounts/{a}/official-accounts/search", post(search))
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}",
            get(get_one).delete(unfollow),
        )
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}/refresh",
            post(refresh),
        )
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}/star",
            axum::routing::put(set_star),
        )
        .api_route("/v1/accounts/{a}/official-accounts/{id}/menu", get(menu))
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}/menu-clicks",
            post(click_menu),
        )
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}/notices",
            get(notices),
        )
}

#[cfg(test)]
pub(crate) const ROUTES: &[Route] = &[
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/official-accounts",
        id: "listOfficialAccounts",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::Type("OfficialAccountsQuery"),
        response: Payload::Type("OfficialAccountList"),
        status: 200,
        sdk: &[("response", "OfficialAccountList")],
        summary: "List followed Official Accounts from the saved profile, with optional kind, star and search filters.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/official-accounts/feed",
        id: "officialAccountsFeed",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::Type("OfficialAccountFeedQuery"),
        response: Payload::Type("OfficialAccountFeed"),
        status: 200,
        sdk: &[("response", "OfficialAccountFeed")],
        summary: "Read saved Official Account article pushes in newest-first order, with optional local text search and per-item expansion for multi-article pushes.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/official-accounts/{id}",
        id: "getOfficialAccount",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("OfficialAccount"),
        status: 200,
        sdk: &[("response", "OfficialAccount")],
        summary: "Show one followed Official Account's profile, flags and menu summary from the saved profile.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/official-accounts/{id}/refresh",
        id: "refreshOfficialAccount",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("OfficialAccount"),
        status: 200,
        sdk: &[("response", "OfficialAccount")],
        summary: "Fetch the latest public attributes and menu metadata for one followed Official Account from WeChat and update the saved profile.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/official-accounts/search",
        id: "searchOfficialAccounts",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::Type("OfficialAccountSearchRequest"),
        query: Payload::None,
        response: Payload::Type("OfficialAccountSearchResult"),
        status: 200,
        sdk: &[
            ("request", "OfficialAccountSearchRequest"),
            ("response", "OfficialAccountSearchResult"),
        ],
        summary: "Search for an Official Account by exact public WeChat ID or alias and return a session-bound follow handle.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/official-accounts",
        id: "followOfficialAccount",
        tag: "official-accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::Required,
        request: Payload::Type("FollowOfficialAccountRequest"),
        query: Payload::None,
        response: Payload::Type("NativeOperation"),
        status: 202,
        sdk: &[
            ("request", "FollowOfficialAccountRequest"),
            ("response", "NativeOperation"),
        ],
        summary: "Follow an Official Account using either an opaque search targetRef or a direct Official Account ID.",
    },
    Route {
        method: "DELETE",
        path: "/v1/accounts/{a}/official-accounts/{id}",
        id: "unfollowOfficialAccount",
        tag: "official-accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("NativeOperation"),
        status: 202,
        sdk: &[("response", "NativeOperation")],
        summary: "Unfollow a saved Official Account while retaining its local chat history.",
    },
    Route {
        method: "PUT",
        path: "/v1/accounts/{a}/official-accounts/{id}/star",
        id: "setOfficialAccountStarred",
        tag: "official-accounts",
        scope: Scope::One("admin"),
        idempotency: Idempotency::No,
        request: Payload::Type("OfficialAccountStarRequest"),
        query: Payload::None,
        response: Payload::Type("NativeOperation"),
        status: 202,
        sdk: &[
            ("request", "OfficialAccountStarRequest"),
            ("response", "NativeOperation"),
        ],
        summary: "Star or unstar a followed Official Account.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/official-accounts/{id}/menu",
        id: "officialAccountMenu",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("OfficialAccountMenu"),
        status: 200,
        sdk: &[("response", "OfficialAccountMenu")],
        summary: "Read the parsed custom menu tree for one saved Official Account from the profile.",
    },
    Route {
        method: "POST",
        path: "/v1/accounts/{a}/official-accounts/{id}/menu-clicks",
        id: "clickOfficialAccountMenu",
        tag: "official-accounts",
        scope: Scope::One("send"),
        idempotency: Idempotency::Required,
        request: Payload::Type("OfficialAccountMenuClickRequest"),
        query: Payload::None,
        response: Payload::Type("NativeOperation"),
        status: 202,
        sdk: &[
            ("request", "OfficialAccountMenuClickRequest"),
            ("response", "NativeOperation"),
        ],
        summary: "Trigger one custom menu click button on a followed Official Account.",
    },
    Route {
        method: "GET",
        path: "/v1/accounts/{a}/official-accounts/{id}/notices",
        id: "officialAccountNotices",
        tag: "official-accounts",
        scope: Scope::One("read"),
        idempotency: Idempotency::No,
        request: Payload::None,
        query: Payload::None,
        response: Payload::Type("OfficialAccountNotices"),
        status: 200,
        sdk: &[("response", "OfficialAccountNotices")],
        summary: "Read subscribe-message notification settings for one saved Official Account from WeChat (read-only).",
    },
];

pub(crate) fn declarations() -> [String; 18] {
    use ts_rs::TS;
    [
        wechat_core::OfficialAccountKind::decl(),
        wechat_core::OfficialAccountMenuItemKind::decl(),
        wechat_core::OfficialAccountSubMenuItem::decl(),
        wechat_core::OfficialAccountMenuItem::decl(),
        OfficialAccount::decl(),
        OfficialAccountList::decl(),
        OfficialAccountsQuery::decl(),
        wechat_core::OfficialAccountFeedItem::decl(),
        OfficialAccountFeed::decl(),
        OfficialAccountFeedQuery::decl(),
        OfficialAccountSearchRequest::decl(),
        OfficialAccountSearchResult::decl(),
        FollowOfficialAccountRequest::decl(),
        OfficialAccountStarRequest::decl(),
        OfficialAccountMenu::decl(),
        OfficialAccountMenuClickRequest::decl(),
        wechat_core::OfficialAccountNoticeTemplate::decl(),
        OfficialAccountNotices::decl(),
    ]
}

async fn list(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(query): Query<OfficialAccountsQuery>,
) -> ApiResult<Json<OfficialAccountList>> {
    c.require(Some(&a), "read")?;
    let account = a.clone();
    Ok(Json(
        app.core
            .read(&a, move |core| core.official_accounts(&account, &query))
            .await?,
    ))
}

async fn get_one(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<OfficialAccount>> {
    c.require(Some(&a), "read")?;
    let account = a.clone();
    Ok(Json(
        app.core
            .read(&a, move |core| core.official_account(&account, &id))
            .await?,
    ))
}

async fn refresh(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<OfficialAccount>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.refresh_official_account(&a, &id).await?))
}

async fn feed(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Query(query): Query<OfficialAccountFeedQuery>,
) -> ApiResult<Json<OfficialAccountFeed>> {
    c.require(Some(&a), "read")?;
    let account = a.clone();
    Ok(Json(
        app.core
            .read(&a, move |core| {
                core.official_accounts_feed(&account, &query)
            })
            .await?,
    ))
}

async fn search(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    Json(input): Json<OfficialAccountSearchRequest>,
) -> ApiResult<Json<OfficialAccountSearchResult>> {
    c.require(Some(&a), "read")?;
    Ok(Json(
        app.core.search_official_account(&a, &input.query).await?,
    ))
}

async fn follow(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path(a): Path<String>,
    headers: HeaderMap,
    Json(input): Json<FollowOfficialAccountRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let key = idempotency_key(&headers)?;
    let op = app.core.follow_official_account(&a, input, key).await?;
    crate::contact_requests::accepted(op)
}

async fn unfollow(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let op = app
        .core
        .unfollow_official_account(&a, &id, &crate::contact_requests::attempt_key())
        .await?;
    crate::contact_requests::accepted(op)
}

async fn set_star(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    Json(input): Json<OfficialAccountStarRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "admin")?;
    let op = app
        .core
        .set_official_account_starred(
            &a,
            &id,
            input.starred,
            &crate::contact_requests::attempt_key(),
        )
        .await?;
    crate::contact_requests::accepted(op)
}

async fn menu(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<OfficialAccountMenu>> {
    c.require(Some(&a), "read")?;
    let account = a.clone();
    Ok(Json(
        app.core
            .read(&a, move |core| core.official_account_menu(&account, &id))
            .await?,
    ))
}

async fn click_menu(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<OfficialAccountMenuClickRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    c.require(Some(&a), "send")?;
    let key = idempotency_key(&headers)?;
    let op = app
        .core
        .click_official_account_menu(&a, &id, input, key)
        .await?;
    crate::contact_requests::accepted(op)
}

pub(crate) fn is_menu_click_operation(op: &wechat_store::Operation) -> bool {
    op.kind == "contact_mutation"
        && op.result["action"].as_str() == Some("click_official_account_menu")
}

async fn notices(
    State(app): State<App>,
    Extension(c): Extension<Claims>,
    Path((a, id)): Path<(String, String)>,
) -> ApiResult<Json<OfficialAccountNotices>> {
    c.require(Some(&a), "read")?;
    Ok(Json(app.core.official_account_notices(&a, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;
    use wechat_core::upstream::{Upstream, UpstreamKind};
    use wechat_protocol::official_accounts::{BizAttrEntry, BizAttrSyncReply};
    use wechat_protocol::AccountState;

    const OWNER: &str = "owner-token-0123456789abcdef0123456789abcdef";

    struct MockUpstream;
    impl Upstream for MockUpstream {
        fn kind(&self) -> UpstreamKind {
            UpstreamKind::Native
        }
        fn sync_official_account_attributes(
            &self,
            _state: &mut AccountState,
            _username: &str,
            _last_attr_version: &[u8],
        ) -> Result<BizAttrSyncReply> {
            Ok(BizAttrSyncReply {
                last_attr_version: b"v2".to_vec(),
                attributes: vec![BizAttrEntry {
                    key: "Signature".into(),
                    value: "Updated summary".into(),
                }],
            })
        }
        fn official_account_notices(
            &self,
            _state: &mut AccountState,
            _username: &str,
            _action: wechat_protocol::official_accounts::SubscribeMsgReadAction,
        ) -> Result<wechat_protocol::official_accounts::SubscribeMsgReply> {
            Ok(wechat_protocol::official_accounts::SubscribeMsgReply {
                is_open: true,
                wording: Some("Allow notices".into()),
                account_name: Some("Demo OA".into()),
                account_icon_url: None,
                notify_switch_status: Some(1),
                items: Vec::new(),
            })
        }
        fn lookup_contacts_raw(
            &self,
            _state: &mut AccountState,
            usernames: &[String],
        ) -> Result<Vec<u8>> {
            use wechat_protocol::protobuf as p;
            let user = usernames.first().map(String::as_str).unwrap_or("gh_demo");
            let record = p::message(&[
                p::bytes(1, &p::bytes(1, user.as_bytes())),
                p::bytes(2, &p::bytes(1, b"Demo OA")),
                p::bytes(3, &p::bytes(1, b"DO")),
                p::bytes(4, &p::bytes(1, b"DemoOA")),
                p::uint(5, 0),
                p::bytes(6, &p::buffer(b"")),
                p::uint(7, u64::from(u32::MAX)),
                p::uint(8, 3),
                p::uint(9, 0),
                p::bytes(10, &p::bytes(1, b"")),
                p::bytes(11, &p::bytes(1, b"")),
                p::bytes(12, &p::bytes(1, b"")),
                p::uint(13, 0),
                p::uint(14, 0),
            ])?;
            p::message(&[
                p::bytes(1, &p::uint(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &record),
                p::uint(4, 0),
            ])
        }
        fn contact_rpc_raw(
            &self,
            _state: &mut AccountState,
            rpc: &wechat_protocol::ContactRpc,
        ) -> Result<Vec<u8>> {
            use wechat_protocol::protobuf as p;
            match rpc.cgi {
                106 => {
                    let custom =
                        p::message(&[p::uint(1, 0), p::bytes(2, br#"{"ServiceType":1}"#)])?;
                    p::message(&[
                        p::bytes(1, &p::int32(1, 0)),
                        p::bytes(2, &p::bytes(1, b"v3_demo@stranger")),
                        p::bytes(3, &p::bytes(1, b"Lookup OA")),
                        p::bytes(10, b"Bio"),
                        p::uint(12, 24),
                        p::bytes(24, &custom),
                        p::bytes(26, b"lookup-oa"),
                        p::bytes(30, b"v4_demo@stranger"),
                    ])
                }
                137 => p::message(&[p::bytes(1, &p::int32(1, 0)), p::bytes(2, b"gh_lookup")]),
                359 => p::message(&[p::bytes(1, &p::int32(1, 0))]),
                681 => p::message(&[
                    p::int32(1, 0),
                    p::bytes(
                        2,
                        &p::message(&[
                            p::uint(1, 1),
                            p::bytes(2, &p::varint(0)),
                            p::bytes(3, b""),
                        ])?,
                    ),
                ]),
                _ => anyhow::bail!("unexpected cgi {}", rpc.cgi),
            }
        }
    }

    async fn send_json(
        app: &Router,
        token: &str,
        method: &str,
        uri: &str,
        idempotency_key: Option<&str>,
        payload: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"));
        if let Some(key) = idempotency_key {
            builder = builder.header("idempotency-key", key);
        }
        let body = if let Some(value) = payload {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&value).unwrap())
        } else {
            Body::empty()
        };
        let req = builder.body(body).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        (status, body)
    }

    async fn send(app: &Router, method: &str, uri: &str) -> (StatusCode, Value) {
        send_json(app, OWNER, method, uri, None, None).await
    }

    fn oa_test_router() -> (tempfile::TempDir, Router) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::with_upstream(store.clone(), None, Arc::new(MockUpstream)).unwrap();
        let (location, keys) = crate::test_accounts::profile(&core);
        crate::test_accounts::sign_in(&core);
        let identity = store.account("one").unwrap().profile_path.join("identity");
        core.enable_profile_writes("one", "profile", &identity, &[9; 16])
            .unwrap();
        let state_bytes = store.runtime("one", "account-state").unwrap().unwrap();
        store
            .save_accepted_authorization("one", &state_bytes)
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();

        let fields = wechat_profile::RawFields::from([
            (
                "local_type".into(),
                wechat_profile::SqlValue::Integer("1".into()),
            ),
            (
                "alias".into(),
                wechat_profile::SqlValue::Text("demo".into()),
            ),
            ("flag".into(), wechat_profile::SqlValue::Integer("3".into())),
            (
                "delete_flag".into(),
                wechat_profile::SqlValue::Integer("0".into()),
            ),
            (
                "verify_flag".into(),
                wechat_profile::SqlValue::Integer("24".into()),
            ),
            (
                "nick_name".into(),
                wechat_profile::SqlValue::Text("Demo OA".into()),
            ),
        ]);
        let projection = wechat_profile::ContactRecordProjection::new(
            "gh_demo".into(),
            fields,
            Vec::new(),
            wechat_profile::ContactControlPlan::default(),
        );
        let business = wechat_profile::BusinessContactProjection {
            service_type: 0,
            accept_type: 0,
            child_type: 0,
            brand_flag: 0,
            home_url: String::new(),
            external_info: r#"{"ServiceType":0,"MMBizMenu":{"button_list":[{"id":"10","name":"Help","type":1,"key":"k_help"}]}}"#.into(),
            brand_info: String::new(),
            brand_icon_url: String::new(),
            brand_list: String::new(),
            belong: String::new(),
        };
        let options = wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: "oa-api-test".into(),
        };
        wechat_profile::apply_contact_record(
            &location,
            &keys,
            &projection,
            Some(&business),
            &options,
        )
        .unwrap();
        (dir, router(core, OWNER))
    }

    #[tokio::test]
    async fn official_account_routes_list_get_refresh_and_feed() {
        let (_dir, app) = oa_test_router();

        let (status, list) = send(&app, "GET", "/v1/accounts/one/official-accounts").await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list["total"], 1);
        assert_eq!(list["items"][0]["id"], "gh_demo");

        let (status, detail) =
            send(&app, "GET", "/v1/accounts/one/official-accounts/gh_demo").await;
        assert_eq!(status, StatusCode::OK, "{detail}");
        assert_eq!(detail["displayName"], "Demo OA");

        let (status, missing) =
            send(&app, "GET", "/v1/accounts/one/official-accounts/gh_missing").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(missing["error"]["code"], "official_account_not_found");

        let (status, refreshed) = send(
            &app,
            "POST",
            "/v1/accounts/one/official-accounts/gh_demo/refresh",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{refreshed}");
        assert_eq!(refreshed["signature"], "Updated summary");

        let (status, feed) = send(&app, "GET", "/v1/accounts/one/official-accounts/feed").await;
        assert_eq!(status, StatusCode::OK, "{feed}");
        assert_eq!(feed["items"].as_array().unwrap().len(), 0);
        assert!(feed.get("scanComplete").is_none());

        // `search`, `query`, and `q` aliases all work on GET /official-accounts,
        // and the existing list route stays lenient for tabs/newlines and >256-byte Chinese queries.
        let long_cn = "%E5%B0%91".repeat(100); // 100 Chinese chars (300 UTF-8 bytes)
        let long_cn_uri = format!("/v1/accounts/one/official-accounts?q={long_cn}");
        for (uri, expected_total) in [
            ("/v1/accounts/one/official-accounts?q=demo", 1),
            ("/v1/accounts/one/official-accounts?search=demo", 1),
            ("/v1/accounts/one/official-accounts?query=demo", 1),
            ("/v1/accounts/one/official-accounts?q=demo%09oa%0ademo", 1),
            (long_cn_uri.as_str(), 0),
        ] {
            let (status, matched) = send(&app, "GET", uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {matched}");
            assert_eq!(matched["total"], expected_total, "{uri}");
            if expected_total > 0 {
                assert_eq!(matched["items"][0]["id"], "gh_demo", "{uri}");
            }
        }

        // `search`, `q`, and `query` aliases work on GET /official-accounts/feed and return scanComplete.
        for uri in [
            "/v1/accounts/one/official-accounts/feed?search=demo",
            "/v1/accounts/one/official-accounts/feed?q=demo",
            "/v1/accounts/one/official-accounts/feed?query=demo",
        ] {
            let (status, searched_feed) = send(&app, "GET", uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {searched_feed}");
            assert_eq!(searched_feed["scanComplete"], true, "{uri}");
        }

        // Empty, whitespace-only, and control-character feed searches fail with 400 invalid_request.
        for bad_uri in [
            "/v1/accounts/one/official-accounts/feed?search=",
            "/v1/accounts/one/official-accounts/feed?search=%20%20",
            "/v1/accounts/one/official-accounts/feed?q=%20",
            "/v1/accounts/one/official-accounts/feed?search=a%0ab",
        ] {
            let (status, err) = send(&app, "GET", bad_uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_uri}: {err}");
            assert_eq!(err["error"]["code"], "invalid_request", "{bad_uri}");
        }
    }

    #[tokio::test]
    async fn official_account_management_routes_enforce_scope_idempotency() {
        let (_dir, app) = oa_test_router();

        // Create a read-only token to verify management routes enforce admin scope.
        let (status, issued) = send_json(
            &app,
            OWNER,
            "POST",
            "/v1/tokens",
            None,
            Some(serde_json::json!({
                "name": "readonly-oa-test",
                "scopes": ["read"],
                "accounts": ["one"]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        let read_token = issued["token"].as_str().unwrap().to_owned();

        // POST /search succeeds with read scope and returns opaque targetRef + numeric expiresAt.
        let (status, searched) = send_json(
            &app,
            &read_token,
            "POST",
            "/v1/accounts/one/official-accounts/search",
            None,
            Some(serde_json::json!({ "query": "lookup-oa" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{searched}");
        assert_eq!(searched["displayName"], "Lookup OA");
        assert!(searched["expiresAt"].is_i64());
        let target_ref = searched["targetRef"].as_str().unwrap().to_owned();

        // POST /official-accounts rejects read-only tokens (403) and missing Idempotency-Key (400).
        let (status, forbidden) = send_json(
            &app,
            &read_token,
            "POST",
            "/v1/accounts/one/official-accounts",
            Some("oa-follow-forbidden"),
            Some(serde_json::json!({ "targetRef": target_ref })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{forbidden}");

        let (status, missing_key) = send_json(
            &app,
            OWNER,
            "POST",
            "/v1/accounts/one/official-accounts",
            None,
            Some(serde_json::json!({ "targetRef": target_ref })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{missing_key}");

        let (status, followed) = send_json(
            &app,
            OWNER,
            "POST",
            "/v1/accounts/one/official-accounts",
            Some("oa-follow-ok-1"),
            Some(serde_json::json!({ "targetRef": target_ref })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{followed}");
        assert_eq!(followed["kind"], "contact_mutation");

        // PUT /star and DELETE /official-accounts/{id} require admin scope and take no idempotency key.
        let (status, _) = send_json(
            &app,
            &read_token,
            "PUT",
            "/v1/accounts/one/official-accounts/gh_demo/star",
            None,
            Some(serde_json::json!({ "starred": true })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, starred) = send_json(
            &app,
            OWNER,
            "PUT",
            "/v1/accounts/one/official-accounts/gh_demo/star",
            None,
            Some(serde_json::json!({ "starred": true })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{starred}");

        let (status, _) = send_json(
            &app,
            &read_token,
            "DELETE",
            "/v1/accounts/one/official-accounts/gh_demo",
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, unfollowed) = send_json(
            &app,
            OWNER,
            "DELETE",
            "/v1/accounts/one/official-accounts/gh_demo",
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{unfollowed}");
    }

    #[tokio::test]
    async fn official_account_menu_and_notices_routes_enforce_scope_and_idempotency() {
        let (_dir, app) = oa_test_router();
        let (status, issued) = send_json(
            &app,
            OWNER,
            "POST",
            "/v1/tokens",
            None,
            Some(serde_json::json!({
                "name": "readonly-oa-menus",
                "scopes": ["read"],
                "accounts": ["one"]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{issued}");
        let read_token = issued["token"].as_str().unwrap().to_owned();

        // GET /menu and GET /notices succeed with read scope.
        let (status, menu) = send_json(
            &app,
            &read_token,
            "GET",
            "/v1/accounts/one/official-accounts/gh_demo/menu",
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{menu}");
        assert_eq!(menu["accountId"], "gh_demo");

        let (status, notices) = send_json(
            &app,
            &read_token,
            "GET",
            "/v1/accounts/one/official-accounts/gh_demo/notices",
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{notices}");
        assert_eq!(notices["isOpen"], true);
        assert_eq!(notices["wording"], "Allow notices");

        // POST /menu-clicks requires send scope and Idempotency-Key.
        let (status, _) = send_json(
            &app,
            &read_token,
            "POST",
            "/v1/accounts/one/official-accounts/gh_demo/menu-clicks",
            Some("click-forbidden"),
            Some(serde_json::json!({ "buttonId": 10, "key": "k_help" })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, issued_send) = send_json(
            &app,
            OWNER,
            "POST",
            "/v1/tokens",
            None,
            Some(serde_json::json!({
                "name": "send-only-oa-menus",
                "scopes": ["send"],
                "accounts": ["one"]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{issued_send}");
        let send_token = issued_send["token"].as_str().unwrap().to_owned();

        let (status, _) = send_json(
            &app,
            &send_token,
            "POST",
            "/v1/accounts/one/official-accounts/gh_demo/menu-clicks",
            None,
            Some(serde_json::json!({ "buttonId": 10, "key": "k_help" })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, clicked) = send_json(
            &app,
            &send_token,
            "POST",
            "/v1/accounts/one/official-accounts/gh_demo/menu-clicks",
            Some("click-ok-1"),
            Some(serde_json::json!({ "buttonId": 10, "key": "k_help" })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{clicked}");
        assert_eq!(clicked["kind"], "contact_mutation");
        let click_op_id = clicked["id"].as_str().unwrap();

        // A send-scoped (non-admin) token can poll the menu-click operation...
        let (status, polled) = send_json(
            &app,
            &send_token,
            "GET",
            &format!("/v1/accounts/one/account-operations/{click_op_id}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{polled}");
        assert_eq!(polled["id"], click_op_id);

        // ...but still gets 403 on other contact_mutation operations (such as star).
        let (status, star_op) = send_json(
            &app,
            OWNER,
            "PUT",
            "/v1/accounts/one/official-accounts/gh_demo/star",
            None,
            Some(serde_json::json!({ "starred": true })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{star_op}");
        let star_op_id = star_op["id"].as_str().unwrap();
        let (status, _) = send_json(
            &app,
            &send_token,
            "GET",
            &format!("/v1/accounts/one/account-operations/{star_op_id}"),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
