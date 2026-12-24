//! Mini Program package download URL codecs (`batchgetwxadownloadurl` 1713 and `getwxacdndownloadurl` 1139).

use super::{check_base, encode_comm_request_source, opt_str, opt_u64};
use crate::client::AccountState;
use crate::protobuf as p;
use crate::{wire, MAX_MESSAGE_BYTES};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number for `batchgetwxadownloadurl` (1713).
pub const CGI_BATCH_GET_DOWNLOAD_URL: u16 = 1713;
/// Short-link path for `batchgetwxadownloadurl`.
pub const PATH_BATCH_GET_DOWNLOAD_URL: &str = "/cgi-bin/mmbiz-bin/wxaapp/batchgetwxadownloadurl";
/// CGI number for `getwxacdndownloadurl` (1139).
pub const CGI_GET_WXA_CDN_DOWNLOAD_URL: u16 = 1139;
/// Short-link path for `getwxacdndownloadurl`.
pub const PATH_GET_WXA_CDN_DOWNLOAD_URL: &str = "/cgi-bin/mmbiz-bin/wxaapp/getwxacdndownloadurl";

/// Mac WeChat 4.2.1.9 client version (`0xf2642109`).
pub const WXA_MAC_CLIENT_VERSION: i32 = -228_318_967;
/// Device type string used by Mac WeChat for Mini Program CGIs.
pub const WXA_MAC_DEVICE_TYPE: &str = "UnifiedPCMac";
/// iOS WeChat client version (`0x18003630`).
pub const WXA_IOS_CLIENT_VERSION: i32 = 0x1800_3630;
/// Android WeChat client version (`0x28003637`).
pub const WXA_ANDROID_CLIENT_VERSION: i32 = 0x2800_3637;
/// WeChatAppEx iMac plugin client version (`0x100066dd`).
pub const WXA_IMAC_PLUGIN_CLIENT_VERSION: i32 = 0x1000_66dd;

/// Source of `BaseRequest.SessionKey` when encoding profile-aware Mini Program requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionKeyMode {
    /// Emit a single zero byte (`[0]`).
    #[default]
    Zero,
    /// Emit the literal ASCII placeholder `b"sessionkey"`.
    Literal,
    /// Emit the account's real session key when non-empty (falling back to `[0]`).
    Account,
}

/// Client identity and outer envelope options for profile-aware Mini Program CGIs.
#[derive(Debug, Clone, Default)]
pub struct DownloadRequestProfile {
    /// Override for `BaseRequest.ClientVersion`.
    pub client_version: Option<i32>,
    /// Override for `BaseRequest.DeviceType`.
    pub device_type: Option<String>,
    /// Source of `BaseRequest.SessionKey`.
    pub session_key_mode: SessionKeyMode,
    /// Optional outer MMTLS header client version override.
    pub outer_client_version: Option<u32>,
    /// Optional outer `scene` field (field 3 on `BatchGetDownloadUrlRequest`).
    pub outer_scene: Option<u32>,
    /// Optional `CommRequestSource` scene (field 4 on `BatchGetDownloadUrlRequest`).
    pub request_source_scene: Option<u32>,
}

/// Encode a `BaseRequest` using an explicit [`DownloadRequestProfile`].
pub(crate) fn wxa_base_request(
    account: &AccountState,
    profile: &DownloadRequestProfile,
) -> Result<Vec<u8>> {
    let session_key: &[u8] = match profile.session_key_mode {
        SessionKeyMode::Zero => &[0],
        SessionKeyMode::Literal => b"sessionkey",
        SessionKeyMode::Account if !account.session_key.is_empty() => &account.session_key,
        SessionKeyMode::Account => &[0],
    };
    let client_version = profile
        .client_version
        .unwrap_or(account.device.client_version);
    let device_type = profile
        .device_type
        .as_deref()
        .unwrap_or(&account.device.device_type);
    p::message(&[
        p::bytes(1, session_key),
        p::uint(2, u64::from(account.uin)),
        p::bytes(3, &account.device.device_id),
        p::int32(4, client_version),
        p::bytes(5, device_type.as_bytes()),
        p::uint(6, 0),
    ])
}

/// One package download descriptor for `batchgetwxadownloadurl` (CGI 1713).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadUrlReqSpec {
    /// Target AppID.
    pub app_id: String,
    /// Optional sub-package module name (omitted for integrated package types 0, 12, 22).
    pub module_name: Option<String>,
    /// Requested package version number (`0` implies latest).
    pub app_version: u32,
    /// Package type integer.
    pub package_type: u32,
    /// Version type (`0` release, `1` debug, `2` trial).
    pub version_type: u32,
    /// Whether to request the latest version.
    pub need_latest_version: bool,
    /// Optional supported encryption version.
    pub supported_encrypt_version: Option<u32>,
    /// Optional Mini Program username.
    pub username: Option<String>,
    /// Whether zstd-compressed packages are accepted.
    pub need_zstd: bool,
    /// Whether to echo the account UIN in field 7.
    pub include_uin: bool,
    /// Use the account's real session key in `BaseRequest` field 1.
    pub use_real_session_key: bool,
}

/// Decoded item returned by `batchgetwxadownloadurl` (CGI 1713).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DownloadUrlItem {
    /// Per-item error code (`0` on success).
    pub errcode: i64,
    /// Download URL string.
    pub url: String,
    /// Expected package MD5 digest.
    pub md5: String,
    /// Version reported in response field 5.
    pub app_version: u32,
    /// Whether the URL points to a binary patch.
    pub is_patch: bool,
    /// Whether the payload is zstd-compressed.
    pub is_zstd: bool,
    /// Echoed sub-package module name.
    pub module_name: String,
    /// Echoed package type integer.
    pub package_type: u32,
    /// Echoed AppID.
    #[serde(default)]
    pub package_app_id: String,
    /// Echoed version type, if present.
    #[serde(default)]
    pub package_version_type: Option<u32>,
}

/// Request specification for `getwxacdndownloadurl` (CGI 1139).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CdnDownloadUrlReqSpec {
    /// Target AppID.
    pub app_id: String,
    /// Requested version number.
    pub app_version: u32,
    /// Optional MD5 digest hint.
    pub version_md5: Option<String>,
    /// Package type integer.
    pub package_type: u32,
    /// Optional sub-package module name.
    pub module_name: Option<String>,
    /// Request source scene code.
    pub scene: u32,
}

/// Decoded response from `getwxacdndownloadurl` (CGI 1139).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CdnDownloadUrlResult {
    /// Item return code (`0` on success).
    pub ret: i64,
    /// Primary download URL.
    pub url: String,
    /// URL validity duration in seconds.
    pub lifespan: u32,
    /// Optional patch download URL.
    pub patch_url: String,
    /// Optional zstd download URL.
    pub zstd_url: String,
}

fn is_integrated_package_type(package_type: u32) -> bool {
    matches!(package_type, 0 | 12 | 22)
}

/// Encode `BatchGetDownloadUrlRequest` (CGI 1713) with an explicit client profile.
pub fn encode_batch_get_download_url_requests_with_profile(
    account: &AccountState,
    specs: &[DownloadUrlReqSpec],
    profile: &DownloadRequestProfile,
) -> Result<Vec<u8>> {
    ensure!(!specs.is_empty(), "At least one package spec is required");
    let base = wxa_base_request(account, profile)?;
    let mut parts = vec![p::bytes(1, &base)];
    for spec in specs {
        let mut pkg = vec![p::bytes(1, spec.app_id.as_bytes())];
        if let Some(u) = spec.username.as_deref().filter(|s| !s.is_empty()) {
            pkg.push(p::bytes(2, u.as_bytes()));
        }
        if let Some(m) = spec
            .module_name
            .as_deref()
            .filter(|s| !s.is_empty() && !is_integrated_package_type(spec.package_type))
        {
            pkg.push(p::bytes(3, m.as_bytes()));
        }
        pkg.push(p::uint(4, u64::from(spec.package_type)));
        pkg.push(p::uint(5, u64::from(spec.version_type)));
        let req_pkg = p::message(&pkg)?;
        let mut item_parts = vec![p::bytes(1, &req_pkg)];
        if let Some(enc) = spec.supported_encrypt_version {
            item_parts.push(p::uint(3, u64::from(enc)));
        }
        item_parts.push(p::uint(4, u64::from(spec.app_version)));
        item_parts.push(p::uint(
            5,
            u64::from(spec.need_latest_version || spec.app_version == 0),
        ));
        if spec.need_zstd {
            item_parts.push(p::uint(6, 1));
        }
        if spec.include_uin {
            item_parts.push(p::uint(7, u64::from(account.uin)));
        }
        parts.push(p::bytes(2, &p::message(&item_parts)?));
    }
    if let Some(outer_scene) = profile.outer_scene {
        parts.push(p::uint(3, u64::from(outer_scene)));
    }
    if let Some(req_scene) = profile.request_source_scene {
        parts.push(p::bytes(4, &encode_comm_request_source(req_scene)?));
    }
    p::message(&parts)
}

/// Encode `BatchGetDownloadUrlRequest` (CGI 1713) using the account's native profile.
pub fn encode_batch_get_download_url_requests(
    account: &AccountState,
    specs: &[DownloadUrlReqSpec],
    scene: u32,
) -> Result<Vec<u8>> {
    let profile = DownloadRequestProfile {
        session_key_mode: if specs.iter().any(|s| s.use_real_session_key) {
            SessionKeyMode::Account
        } else {
            SessionKeyMode::Zero
        },
        request_source_scene: (scene != 0).then_some(scene),
        ..Default::default()
    };
    encode_batch_get_download_url_requests_with_profile(account, specs, &profile)
}

/// Decode `BatchGetDownloadUrlResponse` (CGI 1713).
pub fn decode_batch_get_download_url_response(raw: &[u8]) -> Result<Vec<DownloadUrlItem>> {
    fn number(fields: &[p::Field], id: u32) -> Result<Option<u64>> {
        match p::optional(fields, id)? {
            Some(p::Value::Varint(n)) => Ok(Some(*n)),
            None => Ok(None),
            _ => bail!("Invalid download metadata field {id}"),
        }
    }
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    let mut items = Vec::new();
    for field in fields.iter().filter(|f| f.number == 2) {
        if let p::Value::Bytes(item_raw) = &field.value {
            let f = p::decode(item_raw)?;
            let _ = u32::try_from(number(&f, 4)?.unwrap_or(0))?;
            let mut item = DownloadUrlItem {
                errcode: number(&f, 1)?.unwrap_or(0) as i64,
                url: opt_str(&f, 2)?.unwrap_or_default(),
                md5: opt_str(&f, 3)?.unwrap_or_default(),
                app_version: u32::try_from(number(&f, 5)?.unwrap_or(0))?,
                is_patch: number(&f, 6)?.unwrap_or(0) != 0,
                is_zstd: number(&f, 7)?.unwrap_or(0) != 0,
                ..Default::default()
            };
            if let Some(pkg_raw) = p::optional_data(&f, 20)? {
                let pf = p::decode(pkg_raw)?;
                item.module_name = opt_str(&pf, 3)?.unwrap_or_default();
                item.package_type = u32::try_from(number(&pf, 4)?.unwrap_or(0))?;
                item.package_app_id = opt_str(&pf, 1)?.unwrap_or_default();
                item.package_version_type = number(&pf, 5)?.map(u32::try_from).transpose()?;
            }
            items.push(item);
        }
    }
    Ok(items)
}

/// Encode `GetWxaAppCDNDownloadUrlRequest` (CGI 1139).
pub fn encode_get_wxa_cdn_download_url_request(
    account: &AccountState,
    spec: &CdnDownloadUrlReqSpec,
) -> Result<Vec<u8>> {
    let base = wire::base_request(&account.device, account.uin, 0)?;
    let src = encode_comm_request_source(spec.scene)?;
    let mut parts = vec![
        p::bytes(1, &base),
        p::uint(2, 0),
        p::bytes(3, spec.app_id.as_bytes()),
        p::uint(4, u64::from(spec.app_version)),
    ];
    if let Some(md5) = spec.version_md5.as_deref().filter(|s| !s.is_empty()) {
        parts.push(p::bytes(5, md5.as_bytes()));
    }
    parts.push(p::uint(6, u64::from(spec.package_type)));
    parts.push(p::uint(7, 0));
    if let Some(m) = spec
        .module_name
        .as_deref()
        .filter(|s| !s.is_empty() && !is_integrated_package_type(spec.package_type))
    {
        parts.push(p::bytes(8, m.as_bytes()));
    }
    parts.push(p::uint(9, 0));
    parts.push(p::uint(18, u64::from(spec.scene)));
    parts.push(p::bytes(19, &src));
    p::message(&parts)
}

/// Decode `GetWxaAppCDNDownloadUrlResponse` (CGI 1139).
pub fn decode_get_wxa_cdn_download_url_response(raw: &[u8]) -> Result<CdnDownloadUrlResult> {
    ensure!(
        raw.len() <= MAX_MESSAGE_BYTES,
        "Mini Program reply exceeds limit"
    );
    let fields = p::decode(raw)?;
    check_base(&fields)?;
    Ok(CdnDownloadUrlResult {
        ret: opt_u64(&fields, 2)?.unwrap_or(0) as i64,
        url: opt_str(&fields, 3)?.unwrap_or_default(),
        lifespan: opt_u64(&fields, 4)?.unwrap_or(0) as u32,
        patch_url: opt_str(&fields, 5)?.unwrap_or_default(),
        zstd_url: opt_str(&fields, 8)?.unwrap_or_default(),
    })
}
