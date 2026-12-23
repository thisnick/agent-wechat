use super::*;
use axum::body::to_bytes;
use tower::ServiceExt;
use wechat_core::upstream::{Upstream, UpstreamKind};
use wechat_protocol::miniprogram::{
    MiniProgramDomains, MiniProgramInfo, MiniProgramPackageLink, MiniProgramRelease,
};
use wechat_protocol::transport::{HttpRequest, HttpResponse, HttpTransport, TransportFuture};
use wechat_protocol::AccountState;

const OWNER: &str = "owner-token-0123456789abcdef0123456789abcdef";
const APP: &str = "wx0123456789abcdef";
/// One file, `/a.js` holding `1`, written out by hand from the package format.
const PACKAGE: &[u8] = b"\xbe\0\0\0\0\0\0\0\x15\0\0\0\x01\xed\0\0\0\x01\
\0\0\0\x05/a.js\0\0\0\x23\0\0\0\x011";
/// `md5sum` of [`PACKAGE`].
const PACKAGE_MD5: &str = "4c89f37f6819a0505374fcae5ddf4993";

struct Program;

impl HttpTransport for Program {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async {
            Ok(HttpResponse {
                status: 200,
                headers: Vec::new(),
                body: PACKAGE.to_vec(),
            })
        })
    }
}

impl Upstream for Program {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }
    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(Program))
    }
    fn mini_program_info(&self, _: &mut AccountState, app_id: &str) -> Result<MiniProgramInfo> {
        Ok(MiniProgramInfo {
            app_id: app_id.into(),
            username: "gh_0@app".into(),
            name: "Demo".into(),
            description: String::new(),
            icon_url: None,
            release: Some(MiniProgramRelease {
                version: 7,
                label: None,
                md5: PACKAGE_MD5.into(),
                size_bytes: None,
                subpackages: Vec::new(),
            }),
            domains: MiniProgramDomains::default(),
        })
    }
    fn mini_program_package_link(
        &self,
        _: &mut AccountState,
        _: &str,
        _: u32,
        _: &str,
    ) -> Result<MiniProgramPackageLink> {
        Ok(MiniProgramPackageLink {
            url: "https://packages.invalid/a".into(),
        })
    }
}

fn setup() -> (tempfile::TempDir, Router) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, Arc::new(Program)).unwrap();
    crate::test_accounts::profile(&core);
    crate::test_accounts::sign_in(&core);
    let state = store.runtime("one", "account-state").unwrap().unwrap();
    store.save_accepted_authorization("one", &state).unwrap();
    let app = router(core, OWNER);
    (temporary, app)
}

async fn get_with(app: &Router, token: &str, path: &str) -> Response {
    let request = axum::http::Request::builder()
        .uri(format!("/v1/accounts/one/mini-programs/{path}"))
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn body(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_is_looked_up_and_its_package_downloaded_as_an_attachment() {
    let (_temporary, app) = setup();
    let response = get_with(&app, OWNER, APP).await;
    assert_eq!(response.status(), StatusCode::OK);
    let info: wechat_core::MiniProgram = serde_json::from_slice(&body(response).await).unwrap();
    assert_eq!((info.app_id.as_str(), info.name.as_str()), (APP, "Demo"));
    assert_eq!(info.release.unwrap().version, 7);

    let response = get_with(&app, OWNER, &format!("{APP}/packages/7/whole")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let header = |name: &str| response.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("content-type"), "application/octet-stream");
    assert_eq!(
        header("content-disposition"),
        format!("attachment; filename=\"{APP}-7.wxapkg\"")
    );
    assert_eq!(header("x-content-type-options"), "nosniff");
    assert_eq!(header("etag"), format!("\"{PACKAGE_MD5}\""));
    assert_eq!(body(response).await, PACKAGE);
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_cannot_be_met_have_their_own_codes() {
    let (_temporary, app) = setup();
    for (path, status, code) in [
        ("wxNOTANAPPID".to_owned(), 400, "invalid_mini_program_app"),
        (
            format!("{APP}/packages/6/whole"),
            409,
            "mini_program_package_changed",
        ),
        (
            format!("{APP}/packages/7/extra"),
            404,
            "mini_program_package_unavailable",
        ),
        (
            format!("{APP}/packages/latest/whole"),
            404,
            "mini_program_package_unavailable",
        ),
    ] {
        let response = get_with(&app, OWNER, &path).await;
        assert_eq!(response.status().as_u16(), status, "{path}");
        let error: Value = serde_json::from_slice(&body(response).await).unwrap();
        assert_eq!(error["error"]["code"], code, "{path}");
    }
}

/// A token for the account with one scope.
async fn scoped_token(app: &Router, scope: &str) -> String {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/tokens")
        .header("authorization", format!("Bearer {OWNER}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            serde_json::json!({"name": scope, "accounts": ["one"], "scopes": [scope]}).to_string(),
        ))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let created: Value = serde_json::from_slice(&body(response).await).unwrap();
    created["token"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_route_needs_its_own_scope() {
    let (_temporary, app) = setup();
    let package = format!("{APP}/packages/7/whole");
    for (scope, allowed, refused) in [
        ("read", APP, package.as_str()),
        ("media", package.as_str(), APP),
    ] {
        let token = scoped_token(&app, scope).await;
        let response = get_with(&app, &token, allowed).await;
        assert_eq!(response.status(), StatusCode::OK, "{scope}");
        let response = get_with(&app, &token, refused).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{scope}");
    }
}
