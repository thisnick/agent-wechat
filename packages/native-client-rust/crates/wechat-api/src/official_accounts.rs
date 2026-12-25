//! Reading followed Official Accounts, refreshing their public attributes and
//! reading their aggregated article feed.
use super::*;
#[cfg(test)]
use crate::http_route_types::{Body as Payload, Idempotency, Route, Scope};
use wechat_core::{
    OfficialAccount, OfficialAccountFeed, OfficialAccountFeedQuery, OfficialAccountList,
    OfficialAccountsQuery,
};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .api_route("/v1/accounts/{a}/official-accounts", get(list))
        .api_route("/v1/accounts/{a}/official-accounts/feed", get(feed))
        .api_route("/v1/accounts/{a}/official-accounts/{id}", get(get_one))
        .api_route(
            "/v1/accounts/{a}/official-accounts/{id}/refresh",
            post(refresh),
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
        summary: "Read saved Official Account article pushes in newest-first order, expanding every article item in multi-article pushes.",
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
];

pub(crate) fn declarations() -> [String; 10] {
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
    }

    async fn send(app: &Router, method: &str, uri: &str) -> (StatusCode, Value) {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {OWNER}"))
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        (status, body)
    }

    #[tokio::test]
    async fn official_account_routes_list_get_refresh_and_feed() {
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
            external_info: r#"{"ServiceType":0}"#.into(),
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

        let app = router(core, OWNER);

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
    }
}
