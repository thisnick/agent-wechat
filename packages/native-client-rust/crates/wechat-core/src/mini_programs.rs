//! Looking up a Mini Program and downloading its package.
//!
//! Both ask WeChat live and store nothing. The package is code from a third party: it is
//! checked and handed over as bytes, and never run.
use crate::account_network::AccountNetworkPermit;
use crate::{blocking, Core};
use anyhow::{ensure, Context, Result};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use ts_rs::TS;
use url::Url;
use wechat_error::codes;
use wechat_miniprogram::{starts_like_package, valid_app_id, MAX_PACKAGE_BYTES};
use wechat_protocol::miniprogram::{MiniProgramInfo, MiniProgramReplyInvalid};
use wechat_protocol::transport::{HttpMethod, HttpRequest, TransportError};
use wechat_protocol::AccountState;

/// Name of the package that holds the main part and every subpackage. It is the only one
/// that can be downloaded.
pub const MINI_PROGRAM_WHOLE_PACKAGE: &str = "whole";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// A Mini Program's public information.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgram {
    /// Public AppID.
    pub app_id: String,
    /// WeChat username, `gh_…@app`.
    pub username: String,
    /// Display name.
    pub name: String,
    /// The developer's description. May be empty.
    pub description: String,
    /// Address of the icon. Omitted when the program has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon_url: Option<String>,
    /// The released version. Omitted when nothing is released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub release: Option<MiniProgramRelease>,
    /// Addresses the program may connect to.
    pub domains: MiniProgramDomains,
}

/// A Mini Program's released version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramRelease {
    /// WeChat's version number.
    pub version: u32,
    /// The developer's own version text. Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    /// MD5 of the whole package, in lowercase hex.
    pub md5: String,
    /// Size of the whole package in bytes. Omitted when WeChat doesn't give it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size_bytes: Option<u32>,
    /// Parts the program loads on demand. The whole package contains them too.
    pub subpackages: Vec<MiniProgramSubpackage>,
}

/// One part of a Mini Program that is loaded on demand.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramSubpackage {
    /// Root path inside the package.
    pub root: String,
    /// MD5 of the part's own package. Omitted when WeChat doesn't give it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub md5: Option<String>,
    /// Size of the part's own package in bytes. Omitted when WeChat doesn't give it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size_bytes: Option<u32>,
    /// Whether the part can run without the main part.
    pub independent: bool,
}

/// Addresses a Mini Program may connect to, by use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MiniProgramDomains {
    /// HTTPS requests.
    pub request: Vec<String>,
    /// WebSocket connections.
    pub web_socket: Vec<String>,
    /// Uploads.
    pub upload: Vec<String>,
    /// Downloads.
    pub download: Vec<String>,
    /// Pages the program may show in a web view.
    pub web_view: Vec<String>,
}

impl From<MiniProgramInfo> for MiniProgram {
    fn from(info: MiniProgramInfo) -> Self {
        Self {
            app_id: info.app_id,
            username: info.username,
            name: info.name,
            description: info.description,
            icon_url: info.icon_url,
            release: info.release.map(|release| MiniProgramRelease {
                version: release.version,
                label: release.label,
                md5: release.md5,
                size_bytes: release.size_bytes,
                subpackages: release
                    .subpackages
                    .into_iter()
                    .map(|part| MiniProgramSubpackage {
                        root: part.root,
                        md5: part.md5,
                        size_bytes: part.size_bytes,
                        independent: part.independent,
                    })
                    .collect(),
            }),
            domains: MiniProgramDomains {
                request: info.domains.request,
                web_socket: info.domains.web_socket,
                upload: info.domains.upload,
                download: info.domains.download,
                web_view: info.domains.web_view,
            },
        }
    }
}

/// A downloaded package whose checksum has been checked. Its file list has not.
pub struct MiniProgramPackage {
    /// The file as WeChat delivered it.
    pub bytes: Vec<u8>,
    /// Its MD5, in lowercase hex.
    pub md5: String,
}

impl Core {
    /// Read a Mini Program's public information from WeChat.
    pub async fn mini_program(
        self: &Arc<Self>,
        account: &str,
        app_id: &str,
    ) -> Result<MiniProgram> {
        ensure!(valid_app_id(app_id), codes::INVALID_MINI_PROGRAM_APP);
        let app_id = app_id.to_owned();
        let info = self
            .mini_program_request(account, "mini_program", move |upstream, state| {
                upstream.mini_program_info(state, &app_id)
            })
            .await?;
        Ok(info.into())
    }

    /// Download a package of the released version. Only that version can be checked against
    /// WeChat's checksum, so asking for another one fails.
    pub async fn mini_program_package(
        self: &Arc<Self>,
        account: &str,
        app_id: &str,
        version: u32,
        package: &str,
    ) -> Result<MiniProgramPackage> {
        ensure!(
            package == MINI_PROGRAM_WHOLE_PACKAGE,
            codes::MINI_PROGRAM_PACKAGE_UNAVAILABLE
        );
        let release = self
            .mini_program(account, app_id)
            .await?
            .release
            .context(codes::MINI_PROGRAM_PACKAGE_UNAVAILABLE)?;
        ensure!(
            release.version == version,
            codes::MINI_PROGRAM_PACKAGE_CHANGED
        );
        ensure!(
            release
                .size_bytes
                .is_none_or(|size| size as usize <= MAX_PACKAGE_BYTES),
            codes::MINI_PROGRAM_PACKAGE_TOO_LARGE
        );
        let (asked, md5) = (app_id.to_owned(), release.md5.clone());
        let link = self
            .mini_program_request(account, "mini_program_package", move |upstream, state| {
                upstream.mini_program_package_link(state, &asked, version, &md5)
            })
            .await?;
        let bytes = self
            .download_mini_program(account, package_address(&link.url)?)
            .await?;
        blocking(move || checked_package(bytes, release.md5)).await
    }

    /// Run one request on the account's session, as an interactive read: it holds the
    /// account guard and session fence, and saves renewed credentials only if nothing
    /// replaced them.
    async fn mini_program_request<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        operation: &'static str,
        request: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState) -> Result<T>
            + Send
            + 'static,
    ) -> Result<T> {
        self.session_request(account, operation, |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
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
                let reply = permit.transfer(&core, &account, || {
                    request(&*core.account_upstream(&account)?, &mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                Ok(reply)
            })
            .await
        })
        .await
        // Only WeChat's answer about the program gets this code. A session that is no longer
        // accepted keeps its own, so the caller is told to sign in again.
        .map_err(|error| {
            let refused = wechat_protocol::ServiceRejected::find(&error).is_some_and(|rejected| {
                matches!(
                    rejected.service,
                    wechat_protocol::Service::MiniProgram
                        | wechat_protocol::Service::MiniProgramPackage
                ) && !rejected.is_session_rejected()
            });
            if refused
                || error
                    .chain()
                    .any(|cause| cause.is::<MiniProgramReplyInvalid>())
            {
                error.context(codes::MINI_PROGRAM_REJECTED)
            } else {
                error
            }
        })
    }

    /// Download from a public address over HTTPS. The transport follows no redirect.
    async fn download_mini_program(self: &Arc<Self>, account: &str, url: Url) -> Result<Vec<u8>> {
        let _permit = self.download_permit(account).await?;
        let response = crate::upstream::public_media_http(&*self.upstream)?
            .send(HttpRequest {
                method: HttpMethod::Get,
                url,
                headers: Vec::new(),
                body: Vec::new(),
                timeout: DOWNLOAD_TIMEOUT,
                max_response_bytes: MAX_PACKAGE_BYTES,
            })
            .await
            // The transport's error can name the signed address, so it is discarded.
            .map_err(|error| {
                let too_large = error
                    .chain()
                    .any(|cause| cause.downcast_ref() == Some(&TransportError::ResponseTooLarge));
                anyhow::anyhow!(if too_large {
                    codes::MINI_PROGRAM_PACKAGE_TOO_LARGE
                } else {
                    codes::MINI_PROGRAM_DOWNLOAD_FAILED
                })
            })?;
        ensure!(response.status == 200, codes::MINI_PROGRAM_DOWNLOAD_FAILED);
        Ok(response.body)
    }
}

/// The address to download from: HTTPS on its usual port, with no sign-in part.
fn package_address(link: &str) -> Result<Url> {
    Url::parse(link)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
        .context(codes::MINI_PROGRAM_DOWNLOAD_FAILED)
}

/// Accept the file only if it is the one WeChat described. Names that can't be unpacked safely
/// don't matter here: the file is handed over whole, and whoever unpacks it checks them.
fn checked_package(bytes: Vec<u8>, md5: String) -> Result<MiniProgramPackage> {
    ensure!(
        starts_like_package(&bytes) && format!("{:x}", Md5::digest(&bytes)) == md5,
        codes::MINI_PROGRAM_PACKAGE_INVALID
    );
    Ok(MiniProgramPackage { bytes, md5 })
}

#[cfg(test)]
#[path = "mini_programs_tests.rs"]
mod tests;
