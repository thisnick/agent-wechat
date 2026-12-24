//! Looking up a Mini Program: its public information and where its package can be downloaded.
//!
//! Both requests are ones the signed-in account's own session makes in WeChat for Linux.
//! Nothing here opens a Mini Program or signs in to one.

use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState, MAX_MESSAGE_BYTES,
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::fmt;

pub(crate) const INFO_CGI: u16 = 1151;
pub(crate) const INFO_PATH: &str = "/cgi-bin/mmbiz-bin/wxaattr/wxaattrsync";
pub(crate) const PACKAGE_LINK_CGI: u16 = 1139;
pub(crate) const PACKAGE_LINK_PATH: &str = "/cgi-bin/mmbiz-bin/wxaapp/getwxacdndownloadurl";

/// Where the program was opened from: WeChat's Mini Program list.
const SCENE_MINI_PROGRAM_LIST: u64 = 1001;
/// The package that holds the main part and every subpackage.
const WHOLE_PACKAGE: u64 = 0;
const MAX_URL_BYTES: usize = 8192;
/// How the list of parts names the main one.
const MAIN_PART: &str = "__APP__";

/// A Mini Program's public information.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiniProgramInfo {
    /// Public AppID.
    pub app_id: String,
    /// WeChat username, `gh_…@app`.
    pub username: String,
    /// Display name.
    pub name: String,
    /// The developer's description. May be empty.
    pub description: String,
    /// Address of the icon, when the program has one.
    pub icon_url: Option<String>,
    /// The released version. `None` when nothing is released.
    pub release: Option<MiniProgramRelease>,
    /// Addresses the program may connect to.
    pub domains: MiniProgramDomains,
}

/// A Mini Program's released version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiniProgramRelease {
    /// WeChat's version number.
    pub version: u32,
    /// The developer's own version text, when there is one.
    pub label: Option<String>,
    /// MD5 of the whole package, as 32 lowercase hex digits.
    pub md5: String,
    /// Size of the whole package in bytes, when WeChat gives it.
    pub size_bytes: Option<u32>,
    /// Parts the program loads on demand. The whole package contains them too.
    pub subpackages: Vec<MiniProgramSubpackage>,
}

/// One part of a Mini Program that is loaded on demand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiniProgramSubpackage {
    /// Root path inside the package.
    pub root: String,
    /// MD5 of the part's own package, when WeChat gives it.
    pub md5: Option<String>,
    /// Size of the part's own package in bytes, when WeChat gives it.
    pub size_bytes: Option<u32>,
    /// Whether the part can run without the main part.
    pub independent: bool,
}

/// Addresses a Mini Program may connect to, by use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

/// A temporary, signed download address for a package. `Debug` output leaves the address out.
#[derive(Clone, PartialEq, Eq)]
pub struct MiniProgramPackageLink {
    /// The address, exactly as WeChat sent it. Check it before use.
    pub url: String,
}

impl fmt::Debug for MiniProgramPackageLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MiniProgramPackageLink")
            .finish_non_exhaustive()
    }
}

/// WeChat's reply about a Mini Program could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiniProgramReplyInvalid;

impl fmt::Display for MiniProgramReplyInvalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mini_program_reply_invalid")
    }
}

impl std::error::Error for MiniProgramReplyInvalid {}

fn source() -> Result<Vec<u8>> {
    p::message(&[p::uint(1, SCENE_MINI_PROGRAM_LIST), p::uint(2, 0)])
}

/// Ask for everything about the program: the empty sync key means nothing is known yet.
pub(crate) fn encode_info_request(account: &AccountState, app_id: &str) -> Result<Vec<u8>> {
    info_fields(
        &wire::base_request(&account.device, account.uin, 0)?,
        app_id,
    )
}

fn info_fields(base: &[u8], app_id: &str) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, base),
        p::bytes(4, app_id.as_bytes()),
        p::bytes(3, &[]),
        p::bytes(7, &source()?),
    ])
}

pub(crate) fn encode_package_link_request(
    account: &AccountState,
    app_id: &str,
    version: u32,
    md5: &str,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    package_link_fields(&base, app_id, version, md5)
}

fn package_link_fields(base: &[u8], app_id: &str, version: u32, md5: &str) -> Result<Vec<u8>> {
    let mut source = source()?;
    source.extend(p::uint(3, 1));
    source.extend(p::uint(4, 0));
    p::message(&[
        p::bytes(1, base),
        p::uint(2, 0),
        p::bytes(3, app_id.as_bytes()),
        p::uint(4, u64::from(version)),
        p::bytes(5, md5.as_bytes()),
        p::uint(6, WHOLE_PACKAGE),
        p::uint(7, 0),
        p::uint(9, 0),
        p::uint(18, SCENE_MINI_PROGRAM_LIST),
        p::bytes(19, &source),
    ])
}

/// Keep a rejection as it is, and report anything else as an unreadable reply.
fn reply<T>(decoded: Result<T>) -> Result<T> {
    decoded.map_err(|error| {
        if ServiceRejected::find(&error).is_some() {
            error
        } else {
            anyhow::Error::new(MiniProgramReplyInvalid)
        }
    })
}

fn accepted(raw: &[u8]) -> Result<Vec<p::Field>> {
    ensure!(raw.len() <= MAX_MESSAGE_BYTES, "reply too large");
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::MiniProgram, p::base_code(&fields)?)?;
    Ok(fields)
}

/// Decode a `wxaattrsync` reply for the program `app_id`. A rejection is a
/// [`ServiceRejected`]; any other failure is a [`MiniProgramReplyInvalid`].
pub(crate) fn decode_info_reply(raw: &[u8], app_id: &str) -> Result<MiniProgramInfo> {
    reply(info(raw, app_id))
}

/// Decode a `getwxacdndownloadurl` reply. Errors are as for [`decode_info_reply`].
pub(crate) fn decode_package_link_reply(raw: &[u8]) -> Result<MiniProgramPackageLink> {
    reply(package_link(raw))
}

fn package_link(raw: &[u8]) -> Result<MiniProgramPackageLink> {
    let fields = accepted(raw)?;
    // A second result code, about this package and not about the session.
    if let Some(value) = p::optional(&fields, 2)? {
        let p::Value::Varint(code) = value else {
            anyhow::bail!("unexpected result type");
        };
        // Negative codes are sent as sign-extended 64-bit numbers.
        ServiceRejected::check_wide(Service::MiniProgramPackage, *code as i64)?;
    }
    let url = std::str::from_utf8(p::data(&fields, 3)?)?;
    ensure!((1..=MAX_URL_BYTES).contains(&url.len()), "address length");
    Ok(MiniProgramPackageLink { url: url.into() })
}

/// The part of `WxaAppInfo` read here.
#[derive(Default, Deserialize)]
struct AppInfo {
    #[serde(rename = "Appid")]
    app_id: Option<String>,
    #[serde(rename = "Network")]
    network: Option<Network>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Network {
    request_domain: Option<Vec<String>>,
    ws_request_domain: Option<Vec<String>>,
    upload_domain: Option<Vec<String>>,
    download_domain: Option<Vec<String>>,
    biz_domain: Option<Vec<String>>,
}

/// The part of `WxaAppVersionInfo` read here.
#[derive(Deserialize)]
struct VersionInfo {
    #[serde(rename = "AppVersion", default)]
    version: u32,
    #[serde(rename = "VersionMD5", default)]
    md5: String,
    code_size: Option<u32>,
    custom_version: Option<String>,
    module_list: Option<Vec<Module>>,
}

#[derive(Deserialize)]
struct Module {
    name: String,
    md5: Option<String>,
    size: Option<u32>,
    #[serde(default)]
    independent: bool,
}

/// The value of an attribute, where an empty one means it isn't set.
fn set(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn valid_md5(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn info(raw: &[u8], app_id: &str) -> Result<MiniProgramInfo> {
    let fields = accepted(raw)?;
    let (mut username, mut name, mut description) = (String::new(), None, String::new());
    let (mut brand_icon, mut head_icon) = (None, None);
    let (mut app, mut version) = (AppInfo::default(), None);
    for field in fields.iter().filter(|field| field.number == 3) {
        let p::Value::Bytes(attribute) = &field.value else {
            anyhow::bail!("unexpected attribute type");
        };
        let attribute = p::decode(attribute)?;
        let value = p::optional_data(&attribute, 2)?.unwrap_or_default();
        match p::data(&attribute, 1)? {
            b"UserName" => username = text(value)?,
            b"NickName" => name = set(text(value)?),
            b"Signature" => description = text(value)?,
            b"BrandIconURL" => brand_icon = set(text(value)?),
            b"BigHeadImgUrl" => head_icon = set(text(value)?),
            b"WxaAppInfo" if !value.is_empty() => app = serde_json::from_slice(value)?,
            b"WxaAppVersionInfo" if !value.is_empty() => {
                version = Some(serde_json::from_slice(value)?);
            }
            _ => {}
        }
    }
    let release = version.map(release).transpose()?.flatten();
    // The reply must be about the program that was asked for. Only one with nothing
    // released may leave its AppID out.
    ensure!(
        app.app_id
            .as_deref()
            .map_or(release.is_none(), |replied| replied == app_id),
        "reply does not name this Mini Program"
    );
    let network = app.network.unwrap_or_default();
    Ok(MiniProgramInfo {
        app_id: app_id.into(),
        username,
        name: name.context("reply has no name")?,
        description,
        icon_url: brand_icon.or(head_icon),
        release,
        domains: MiniProgramDomains {
            request: network.request_domain.unwrap_or_default(),
            web_socket: network.ws_request_domain.unwrap_or_default(),
            upload: network.upload_domain.unwrap_or_default(),
            download: network.download_domain.unwrap_or_default(),
            web_view: network.biz_domain.unwrap_or_default(),
        },
    })
}

fn text(value: &[u8]) -> Result<String> {
    Ok(std::str::from_utf8(value)?.to_owned())
}

/// The released version, or `None` when the reply names none.
fn release(version: VersionInfo) -> Result<Option<MiniProgramRelease>> {
    if version.version == 0 || version.md5.is_empty() {
        return Ok(None);
    }
    ensure!(valid_md5(&version.md5), "package checksum");
    let subpackages = version.module_list.unwrap_or_default().into_iter();
    Ok(Some(MiniProgramRelease {
        version: version.version,
        label: version.custom_version.and_then(set),
        md5: version.md5,
        size_bytes: version.code_size,
        subpackages: subpackages
            .filter(|module| module.name != MAIN_PART)
            .map(|module| MiniProgramSubpackage {
                root: module.name,
                md5: module.md5.and_then(set),
                size_bytes: module.size,
                independent: module.independent,
            })
            .collect(),
    }))
}

#[cfg(test)]
#[path = "miniprogram_tests.rs"]
mod tests;
