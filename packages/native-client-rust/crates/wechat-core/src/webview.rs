//! Authenticated web-page URL upgrade (`geta8key` family) for the built-in WeChat web viewer.
use crate::account_network::AccountNetworkPermit;
use crate::Core;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;
use ts_rs::TS;
use wechat_error::codes;
use wechat_protocol::webview_a8key::{
    select_route, WebA8KeyRequest, WebA8KeyResponse, WebHttpHeader,
};

/// Request to authorize an HTTP or HTTPS web address for the signed-in account.
#[derive(Clone, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebA8KeyResolveRequest {
    /// Target HTTP or HTTPS URL to authorize.
    pub url: String,
    /// Optional WeChat WebView entry scene (defaults to `2`).
    #[serde(default)]
    #[ts(optional)]
    pub scene: Option<u32>,
    /// Optional WeChat WebView trigger reason (defaults to `1`).
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<u32>,
    /// Optional operation code (`2` standard open, `5` minor mode; defaults to `2`).
    #[serde(default)]
    #[ts(optional)]
    pub op_code: Option<u32>,
    /// Optional peer or group username associated with the link.
    #[serde(default)]
    #[ts(optional)]
    pub friend_username: Option<String>,
    /// Optional HTTP referer URL.
    #[serde(default)]
    #[ts(optional)]
    pub referer: Option<String>,
    /// Optional client platform (`ios`, `macos`, `windows`, or `linux`; defaults to the host OS).
    #[serde(default)]
    #[ts(optional)]
    pub platform: Option<String>,
}

impl fmt::Debug for WebA8KeyResolveRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebA8KeyResolveRequest(<redacted>)")
    }
}

/// One HTTP request header returned by WeChat for loading the authorized URL.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebA8KeyHttpHeader {
    /// HTTP header name.
    pub name: String,
    /// HTTP header value.
    pub value: String,
}

impl From<WebHttpHeader> for WebA8KeyHttpHeader {
    fn from(h: WebHttpHeader) -> Self {
        Self {
            name: h.name,
            value: h.value,
        }
    }
}

/// Authorized web-page parameters returned by WeChat for loading in a WebView.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebA8KeyResolution {
    /// Authorized URL to load (or the validated input URL if WeChat returned none).
    pub resolved_url: String,
    /// Optional canonical share URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub share_url: Option<String>,
    /// Optional page title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Server action code (`0` for normal load).
    pub action_code: u32,
    /// Request headers to attach when loading `resolved_url`.
    pub http_headers: Vec<WebA8KeyHttpHeader>,
    /// User-Agent string matching the WeChat client.
    pub user_agent: String,
    /// CGI route name used (`mp-geta8key`, `geta8key`, etc.).
    pub cgi_name: String,
    /// Signed-in account username.
    pub account_username: String,
    /// Hex-formatted client version (`8` uppercase hex digits).
    pub client_version_hex: String,
    /// Whether WeChat returned auth tokens/headers or an upgraded URL.
    pub authenticated: bool,
}

impl fmt::Debug for WebA8KeyResolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebA8KeyResolution")
            .field("cgi_name", &self.cgi_name)
            .field("action_code", &self.action_code)
            .field("authenticated", &self.authenticated)
            .field("material", &"<redacted>")
            .finish()
    }
}

impl From<WebA8KeyResponse> for WebA8KeyResolution {
    fn from(resp: WebA8KeyResponse) -> Self {
        Self {
            resolved_url: resp.resolved_url,
            share_url: resp.share_url,
            title: resp.title,
            action_code: resp.action_code,
            http_headers: resp.http_headers.into_iter().map(Into::into).collect(),
            user_agent: resp.user_agent,
            cgi_name: resp.cgi_name,
            account_username: resp.account_username,
            client_version_hex: resp.client_version_hex,
            authenticated: resp.authenticated,
        }
    }
}

fn default_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else {
        "linux"
    }
}

impl Core {
    /// Authorize an HTTP or HTTPS URL for the signed-in account (`geta8key` family).
    pub async fn resolve_web_a8key(
        self: &Arc<Self>,
        account: &str,
        request: WebA8KeyResolveRequest,
    ) -> Result<WebA8KeyResolution> {
        let op_code = request.op_code.unwrap_or(2);
        select_route(&request.url, op_code).map_err(|e| e.context(codes::INVALID_REQUEST))?;
        if let Some(referer) = &request.referer {
            ensure!(
                referer.len() <= 8192 && !referer.chars().any(char::is_control),
                codes::INVALID_REQUEST
            );
        }
        if let Some(peer) = &request.friend_username {
            ensure!(
                !peer.is_empty() && peer.len() <= 128 && !peer.chars().any(char::is_control),
                codes::INVALID_REQUEST
            );
        }
        let platform = request
            .platform
            .as_deref()
            .filter(|p| matches!(*p, "ios" | "macos" | "windows" | "linux"))
            .map(str::to_owned)
            .unwrap_or_else(|| default_platform().to_owned());
        let mut proto_req = WebA8KeyRequest::new(
            request.url,
            request.scene.unwrap_or(2),
            request.reason.unwrap_or(1),
        );
        proto_req.op_code = op_code;
        proto_req.friend_username = request.friend_username;
        proto_req.referer = request.referer;

        self.session_request(account, "web_a8key", |fence| {
            let core = self.clone();
            let account = account.to_owned();
            let proto_req = proto_req.clone();
            let platform = platform.clone();
            async move {
                let guard = core.lock_account(&account).await?;
                let result: Result<WebA8KeyResolution> = tokio::task::spawn_blocking(move || {
                    let mut permit = AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    let mut state = core.session_state(&account, &fence)?;
                    let expected = core
                        .store
                        .runtime(&account, "account-state")?
                        .context(codes::AUTH_REQUIRED)?;
                    let desired = core.store.runtime(&account, "desired")?;
                    let response = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .resolve_web_a8key(&mut state, &proto_req, &platform)
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    Ok(WebA8KeyResolution::from(response))
                })
                .await
                .context("account worker stopped")?;
                result
            }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{Upstream, UpstreamKind};
    use wechat_protocol::webview_a8key::{WebA8KeyRequest, WebA8KeyResponse, WebHttpHeader};
    use wechat_protocol::AccountState;

    struct FakeWebUpstream;
    impl Upstream for FakeWebUpstream {
        fn kind(&self) -> UpstreamKind {
            UpstreamKind::Native
        }
        fn resolve_web_a8key(
            &self,
            state: &mut AccountState,
            request: &WebA8KeyRequest,
            platform: &str,
        ) -> Result<WebA8KeyResponse> {
            Ok(WebA8KeyResponse {
                resolved_url: format!("{}?pass_ticket=ok", request.url),
                share_url: Some(request.url.clone()),
                title: Some("Article".into()),
                content: None,
                username: None,
                a8key: Some("secret_a8key".into()),
                action_code: 0,
                antispam_ticket: None,
                http_headers: vec![WebHttpHeader {
                    name: "x-wechat-uin".into(),
                    value: state.uin.to_string(),
                }],
                cookie_base64: None,
                user_agent: wechat_protocol::webview_a8key::webview_user_agent(
                    platform,
                    state.device.client_version as u32,
                    &request.language,
                ),
                cgi_name: "mp-geta8key".into(),
                account_username: state.own_username.clone(),
                client_version_hex: format!("{:08X}", state.device.client_version as u32),
                authenticated: true,
            })
        }
    }

    fn fixture() -> (tempfile::TempDir, Arc<Core>) {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let mut login = crate::runtime::tests::state();
        login.device.device_id = vec![b'A'; 16];
        login.uin = 7;
        login.cookie = vec![1; 15];
        login.auto_auth_key = wechat_protocol::protobuf::message(&[
            wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(b"synthetic-a")),
            wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(b"synthetic-b")),
        ])
        .unwrap();
        login.key_info = vec![4; 180];
        login.database_password = vec![42; 32];
        core.test_managed_profile("one", &login).unwrap();
        (temporary, core)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn resolves_authenticated_url_without_leaking_credentials_in_debug() {
        let (_dir, mut core) = fixture();
        let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
        shared.upstream = Arc::new(FakeWebUpstream);
        let resolved = core
            .resolve_web_a8key(
                "one",
                WebA8KeyResolveRequest {
                    url: "https://mp.weixin.qq.com/s/test".into(),
                    scene: None,
                    reason: None,
                    op_code: None,
                    friend_username: None,
                    referer: None,
                    platform: Some("macos".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            resolved.resolved_url,
            "https://mp.weixin.qq.com/s/test?pass_ticket=ok"
        );
        assert_eq!(resolved.cgi_name, "mp-geta8key");
        assert!(resolved.authenticated);
        assert!(resolved.user_agent.contains("UnifiedPCMac"));
        assert!(!format!("{resolved:?}").contains("pass_ticket"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rejects_unsafe_urls_before_locking_account() {
        let (_dir, core) = fixture();
        let err = core
            .resolve_web_a8key(
                "missing",
                WebA8KeyResolveRequest {
                    url: "javascript:alert(1)".into(),
                    scene: None,
                    reason: None,
                    op_code: None,
                    friend_username: None,
                    referer: None,
                    platform: None,
                },
            )
            .await
            .unwrap_err();
        assert!(codes::INVALID_REQUEST.is(&err));
    }
}
