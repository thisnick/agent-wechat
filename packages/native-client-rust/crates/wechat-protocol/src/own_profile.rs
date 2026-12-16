//! Personal profile wire codecs for the logged-in account:
//!
//! - Reading the account's full personal profile via CGI 302 (`getprofile`),
//!   returning `ModUserInfo` and `UserInfoExt` (including avatar URLs, pat
//!   suffix and `SnsUserInfo` Moments cover references).
//! - Mutating nickname and signature via CGI 681 (`oplog`) opcode 64, gender
//!   and region via opcode 1 (`ModUserInfo`, `BitFlag = 0x80`), and pat suffix
//!   via opcode 222 (`ModPatSuffixOplog`).
//! - Uploading a new own avatar via CGI 157 (`uploadhdheadimg`, direct chunked
//!   `UploadMode = 0`, sequential chunks up to 256 KiB with chunk-0 fallback).
//! - Reading and revoking/resetting the account's own QR code via CGI 168
//!   (`getqrcode`, `OpCode = 0` or `2`).
//!
//! All encoders and decoders here are pure Rust and sans-I/O so they work on
//! both native targets and `wasm32-unknown-unknown`.
use crate::{
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState,
};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI number of `getprofile`.
pub const GET_PROFILE_CGI: u16 = 302;
/// Path of `getprofile`.
pub const GET_PROFILE_PATH: &str = "/cgi-bin/micromsg-bin/getprofile";
/// CGI number of `oplog`.
pub const OPLOG_CGI: u16 = 681;
/// Path of `oplog`.
pub const OPLOG_PATH: &str = "/cgi-bin/micromsg-bin/oplog";
/// CGI number of `uploadhdheadimg`.
pub const UPLOAD_HD_HEAD_IMG_CGI: u16 = 157;
/// Path of `uploadhdheadimg`.
pub const UPLOAD_HD_HEAD_IMG_PATH: &str = "/cgi-bin/micromsg-bin/uploadhdheadimg";
/// CGI number of `getqrcode`.
pub const OWN_QR_CODE_CGI: u16 = 168;
/// Path of `getqrcode`.
pub const OWN_QR_CODE_PATH: &str = "/cgi-bin/micromsg-bin/getqrcode";

/// Maximum chunk size for direct `uploadhdheadimg` uploads (256 KiB;
/// `NativeClient::upload_own_avatar` steps down to 60 KiB or 8 KiB if the
/// first chunk is rejected).
pub const AVATAR_UPLOAD_CHUNK_BYTES: usize = 256 * 1024;
/// Maximum encoded avatar payload accepted for upload (10 MiB).
pub const MAX_AVATAR_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
/// Maximum QR image bytes accepted from CGI 168 (2 MiB).
const MAX_OWN_QR_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum UTF-8 byte length of a nickname.
pub const MAX_NICKNAME_BYTES: usize = 64;
/// Maximum display units for a personal signature ("What's Up": 1 per ASCII
/// scalar, 2 per non-ASCII scalar, matching official clients' 60-unit / 30-CJK
/// ceiling).
pub const MAX_SIGNATURE_UNITS: usize = 60;
/// Maximum UTF-8 byte length of a pat suffix ("Tickle").
pub const MAX_PAT_SUFFIX_BYTES: usize = 16;
/// Maximum UTF-8 byte length of one region component (country, province, city).
pub const MAX_REGION_PART_BYTES: usize = 64;

/// `ModUserInfo` `BitFlag` set by official clients when updating gender,
/// region, signature and personal card via oplog opcode 1.
const MOD_USER_INFO_PERSON_CARD_BITFLAG: u32 = 0x80;
/// `HeadImgType` for the account's own normal avatar in `uploadhdheadimg`.
const HEAD_IMG_TYPE_OWN: u32 = 1;

/// Gender reported by `ModUserInfo.Sex`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnProfileGender {
    /// Not set (`0`). Note: once a gender is set to Male or Female on WeChat's
    /// servers, sending `0` is ignored by the server.
    #[default]
    Unspecified,
    /// Male (`1`).
    Male,
    /// Female (`2`).
    Female,
}

impl OwnProfileGender {
    /// Convert a wire `Sex` integer into [`OwnProfileGender`].
    pub fn from_wire(value: u32) -> Self {
        match value {
            1 => Self::Male,
            2 => Self::Female,
            _ => Self::Unspecified,
        }
    }

    /// Convert into WeChat's wire `Sex` integer (`0`, `1`, or `2`).
    pub fn as_wire(self) -> u32 {
        match self {
            Self::Unspecified => 0,
            Self::Male => 1,
            Self::Female => 2,
        }
    }
}

/// Moments profile header metadata carried inside `UserInfoExt.SnsUserInfo`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OwnMomentsProfile {
    /// `SnsUserInfo.SnsFlag` (field 1).
    pub sns_flag: u32,
    /// `SnsUserInfo.SnsBGImgID` (field 2): URL of the Moments cover preview.
    pub sns_bg_img_id: String,
    /// `SnsUserInfo.SnsBGObjectID` (field 3): `SnsObject` ID of the Moments cover.
    pub sns_bg_object_id: u64,
    /// `SnsUserInfo.SnsFlagEx` (field 4).
    pub sns_flag_ex: u32,
    /// `SnsUserInfo.SnsPrivacyRecent` (field 5).
    pub sns_privacy_recent: u32,
}

/// Decoded `getprofile` (CGI 302) reply for the logged-in account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OwnProfile {
    /// Account WeChat username (`wxid_...`).
    pub username: String,
    /// Display nickname (`ModUserInfo.NickName`).
    pub nickname: String,
    /// Custom WeChat ID (`ModUserInfo.Alias`), empty when unset.
    pub alias: String,
    /// Gender (`ModUserInfo.Sex`).
    pub gender: OwnProfileGender,
    /// Country code or label (`ModUserInfo.Country`).
    pub country: String,
    /// Province or state (`ModUserInfo.Province`).
    pub province: String,
    /// City (`ModUserInfo.City`).
    pub city: String,
    /// Personal signature / "What's Up" (`ModUserInfo.Signature`).
    pub signature: String,
    /// `ModUserInfo.PersonalCard` flag.
    pub personal_card: u32,
    /// Full-resolution avatar URL (`UserInfoExt.BigHeadImgUrl`).
    pub big_head_img_url: String,
    /// Thumbnail avatar URL (`UserInfoExt.SmallHeadImgUrl`).
    pub small_head_img_url: String,
    /// Pat / "Tickle" suffix (`UserInfoExt.PatSuffix`).
    pub pat_suffix: String,
    /// Pat suffix version counter (`UserInfoExt.PatSuffixVersion`).
    pub pat_suffix_version: u32,
    /// Moments cover & privacy metadata (`UserInfoExt.SnsUserInfo`).
    pub moments: OwnMomentsProfile,
}

/// One self-profile oplog operation sent through CGI 681 (`oplog`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum OwnProfileOplog {
    /// Update nickname via opcode 64 (`{1: 1, 2: nickname}`).
    Nickname(String),
    /// Update signature via opcode 64 (`{1: 2, 2: signature}`).
    Signature(String),
    /// Update pat suffix ("Tickle") via opcode 222 (`{1: suffix}`).
    PatSuffix(String),
    /// Update gender and/or region via opcode 1 (`ModUserInfo`, `BitFlag = 0x80`).
    /// Callers must merge unchanged fields from a fresh `getprofile` snapshot so
    /// untouched person-card fields are preserved.
    PersonCard {
        /// Target gender (`Sex`).
        gender: OwnProfileGender,
        /// Target country (`Country`).
        country: String,
        /// Target province/state (`Province`).
        province: String,
        /// Target city (`City`).
        city: String,
        /// Current signature to preserve in the merged `ModUserInfo`.
        signature: String,
        /// `PersonalCard` value (clamped to at least 1 on wire).
        personal_card: u32,
    },
}

/// Decoded CGI 681 (`oplog`) reply for personal-profile operations.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnProfileOplogReply {
    /// Top-level `OplogResponse.Ret` (field 1).
    pub service_code: i32,
    /// Per-command status codes from `OplogRet.Ret` (field 2).
    pub command_results: Vec<i32>,
    /// Optional server error descriptions from `OplogRet.ErrMsg` (field 3).
    pub error_messages: Vec<String>,
}

/// One chunk submitted to CGI 157 (`uploadhdheadimg`, direct `UploadMode = 0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarUploadChunk {
    /// Total encoded JPEG size in bytes (`TotalLen`).
    pub total_len: u32,
    /// Byte offset of `data` (`StartPos`).
    pub start_pos: u32,
    /// Chunk bytes (up to [`AVATAR_UPLOAD_CHUNK_BYTES`]).
    pub data: Vec<u8>,
    /// Lowercase hex MD5 of the complete JPEG payload (`ImgHash` / `FinalImgMd5sum`).
    pub md5_hex: String,
}

/// Decoded CGI 157 (`uploadhdheadimg`) reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UploadedAvatar {
    /// Total expected bytes reported by the server (`TotalLen`, field 2).
    pub total_len: u32,
    /// Next expected byte offset (`StartPos`, field 3); equals `total_len` when complete.
    pub start_pos: u32,
    /// Server-confirmed MD5 once the final chunk completes (`FinalImgMd5sum`, field 4).
    pub final_md5: String,
    /// New full-size avatar URL once complete (`BigHeadImgUrl`, field 5).
    pub big_head_img_url: String,
    /// New thumbnail avatar URL once complete (`SmallHeadImgUrl`, field 6).
    pub small_head_img_url: String,
}

impl UploadedAvatar {
    /// Construct an [`UploadedAvatar`] from its decoded response fields.
    pub fn new(
        total_len: u32,
        start_pos: u32,
        final_md5: String,
        big_head_img_url: String,
        small_head_img_url: String,
    ) -> Self {
        Self {
            total_len,
            start_pos,
            final_md5,
            big_head_img_url,
            small_head_img_url,
        }
    }
}

/// Visual style requested from CGI 168 (`getqrcode`) for the account's own QR code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnQrCodeStyle {
    /// Classic style (`Style = 0`); WeChat typically returns both image bytes and URL.
    #[default]
    Classic,
    /// Colorful/modern style (`Style = 994`); WeChat may return URL only so the
    /// client renders the QR image locally.
    Colorful,
}

impl OwnQrCodeStyle {
    /// Wire `Style` constant sent in `GetQRCodeRequest` field 3.
    pub fn as_wire(self) -> u32 {
        match self {
            Self::Classic => 0,
            Self::Colorful => 994,
        }
    }
}

/// Decoded CGI 168 (`getqrcode`) reply for the logged-in account.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OwnQrCode {
    /// Finished QR image bytes (field 2), empty when WeChat sent only `url`.
    pub image: Vec<u8>,
    /// QR code text/link (field 9), when present.
    pub url: Option<String>,
    /// Style number returned by the server (field 5).
    pub style: u32,
    /// Footer caption returned by the server (field 6).
    pub footer: String,
    /// Revoke identifier returned by the server (field 7).
    pub revoke_id: String,
    /// Revoke wording returned by the server (field 8).
    pub revoke_wording: String,
    /// Status code returned by the server (field 12).
    pub status: u32,
}

/// Count half-width display units of a personal signature (ASCII = 1, non-ASCII = 2).
pub fn signature_display_units(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_ascii() { 1 } else { 2 })
        .sum()
}

fn sk_string(value: &str) -> Vec<u8> {
    p::bytes(1, value.as_bytes())
}

fn signed_i32(v: u64) -> i32 {
    v as i64 as i32
}

fn optional_u32(fields: &[p::Field], number: u32) -> Result<u32> {
    match p::optional(fields, number)? {
        None => Ok(0),
        Some(p::Value::Varint(v)) => Ok(*v as u32),
        _ => bail!("own_profile_unavailable"),
    }
}

fn optional_u64(fields: &[p::Field], number: u32) -> Result<u64> {
    match p::optional(fields, number)? {
        None => Ok(0),
        Some(p::Value::Varint(v)) => Ok(*v),
        _ => bail!("own_profile_unavailable"),
    }
}

fn optional_text(fields: &[p::Field], number: u32) -> Result<String> {
    match p::optional_data(fields, number)? {
        None => Ok(String::new()),
        Some(raw) => Ok(std::str::from_utf8(raw)?.to_owned()),
    }
}

fn optional_sk_text(fields: &[p::Field], number: u32) -> Result<String> {
    match p::optional_data(fields, number)? {
        None => Ok(String::new()),
        Some(raw) => {
            let inner = p::decode(raw)?;
            optional_text(&inner, 1)
        }
    }
}

fn check_no_control_chars(value: &str, allow_newlines: bool) -> Result<()> {
    let valid = value
        .chars()
        .all(|c| !c.is_control() || (allow_newlines && matches!(c, '\n' | '\r' | '\t')));
    ensure!(valid, "invalid_own_profile_field");
    Ok(())
}

/// Build CGI 302 (`getprofile`) request for `state.own_username`.
pub fn get_profile_request(state: &AccountState) -> Result<Vec<u8>> {
    ensure!(!state.own_username.is_empty(), "invalid_own_profile_field");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
    ])
}

/// Decode a CGI 302 (`getprofile`) response into [`OwnProfile`].
pub fn decode_get_profile(raw: &[u8]) -> Result<OwnProfile> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::OwnProfile, p::base_code(&fields)?)?;
    let mut out = OwnProfile::default();
    if let Some(ui_raw) = p::optional_data(&fields, 2)? {
        let ui = p::decode(ui_raw)?;
        out.username = optional_sk_text(&ui, 2)?;
        out.nickname = optional_sk_text(&ui, 3)?;
        out.gender = OwnProfileGender::from_wire(optional_u32(&ui, 10)?);
        out.province = optional_text(&ui, 11)?;
        out.city = optional_text(&ui, 12)?;
        out.signature = optional_text(&ui, 13)?;
        out.personal_card = optional_u32(&ui, 14)?;
        out.alias = optional_text(&ui, 27)?;
        out.country = optional_text(&ui, 38)?;
    }
    if let Some(ext_raw) = p::optional_data(&fields, 3)? {
        let ext = p::decode(ext_raw)?;
        if let Some(sns_raw) = p::optional_data(&ext, 1)? {
            let sns = p::decode(sns_raw)?;
            out.moments = OwnMomentsProfile {
                sns_flag: optional_u32(&sns, 1)?,
                sns_bg_img_id: optional_text(&sns, 2)?,
                sns_bg_object_id: optional_u64(&sns, 3)?,
                sns_flag_ex: optional_u32(&sns, 4)?,
                sns_privacy_recent: optional_u32(&sns, 5)?,
            };
        }
        out.big_head_img_url = optional_text(&ext, 9)?;
        out.small_head_img_url = optional_text(&ext, 10)?;
        out.pat_suffix = optional_text(&ext, 38)?;
        out.pat_suffix_version = optional_u32(&ext, 39)?;
    }
    ensure!(!out.username.is_empty(), "own_profile_unavailable");
    Ok(out)
}

const MAX_PERSON_CARD_WIRE_FIELD_BYTES: usize = 4096;

fn encode_single_oplog(op: &OwnProfileOplog) -> Result<(u32, Vec<u8>)> {
    match op {
        OwnProfileOplog::Nickname(value) => {
            ensure!(
                !value.trim().is_empty() && value.len() <= MAX_NICKNAME_BYTES,
                "invalid_own_profile_field"
            );
            check_no_control_chars(value, false)?;
            Ok((
                64,
                p::message(&[p::uint(1, 1), p::bytes(2, value.as_bytes())])?,
            ))
        }
        OwnProfileOplog::Signature(value) => {
            ensure!(
                signature_display_units(value) <= MAX_SIGNATURE_UNITS,
                "invalid_own_profile_field"
            );
            check_no_control_chars(value, true)?;
            Ok((
                64,
                p::message(&[p::uint(1, 2), p::bytes(2, value.as_bytes())])?,
            ))
        }
        OwnProfileOplog::PatSuffix(value) => {
            ensure!(
                value.len() <= MAX_PAT_SUFFIX_BYTES,
                "invalid_own_profile_field"
            );
            check_no_control_chars(value, false)?;
            Ok((222, p::bytes(1, value.as_bytes())))
        }
        OwnProfileOplog::PersonCard {
            gender,
            country,
            province,
            city,
            signature,
            personal_card,
        } => {
            // `PersonCard` carries server-supplied pass-through fields alongside the
            // field being edited, so only enforce a generous wire framing bound here;
            // callers validate user-supplied fields before building oplogs.
            for field in [
                country.as_str(),
                province.as_str(),
                city.as_str(),
                signature.as_str(),
            ] {
                ensure!(
                    field.len() <= MAX_PERSON_CARD_WIRE_FIELD_BYTES && !field.contains('\0'),
                    "invalid_own_profile_field"
                );
            }
            let payload = p::message(&[
                p::uint(1, u64::from(MOD_USER_INFO_PERSON_CARD_BITFLAG)),
                p::bytes(2, &sk_string("")),
                p::bytes(3, &sk_string("")),
                p::uint(4, 0),
                p::bytes(5, &sk_string("")),
                p::bytes(6, &sk_string("")),
                p::uint(7, 0),
                p::uint(8, 0),
                p::bytes(9, b""),
                p::uint(10, u64::from(gender.as_wire())),
                p::bytes(11, province.as_bytes()),
                p::bytes(12, city.as_bytes()),
                p::bytes(13, signature.as_bytes()),
                p::uint(14, u64::from((*personal_card).max(1))),
                p::bytes(38, country.as_bytes()),
            ])?;
            Ok((1, payload))
        }
    }
}

/// Build a CGI 681 (`oplog`) request carrying one or more personal-profile operations.
pub fn own_profile_oplog_request(ops: &[OwnProfileOplog]) -> Result<Vec<u8>> {
    ensure!(
        !ops.is_empty() && ops.len() <= 8,
        "invalid_own_profile_field"
    );
    let mut parts = vec![p::uint(1, ops.len() as u64)];
    for op in ops {
        let (opcode, payload) = encode_single_oplog(op)?;
        let item = p::message(&[
            p::uint(1, u64::from(opcode)),
            p::bytes(2, &p::buffer(&payload)),
        ])?;
        parts.push(p::bytes(2, &item));
    }
    Ok(p::bytes(1, &p::message(&parts)?))
}

/// Decode a CGI 681 (`oplog`) reply for `expected_count` personal-profile operations.
pub fn decode_own_profile_oplog(raw: &[u8], expected_count: usize) -> Result<OwnProfileOplogReply> {
    let fields = p::decode(raw)?;
    let service_code = signed_i32(p::scalar(&fields, 1)?);
    if service_code != 0 {
        return Err(ServiceRejected::new(Service::OwnProfile, service_code).into());
    }
    let ret = p::decode(p::data(&fields, 2)?)?;
    let count = usize::try_from(p::scalar(&ret, 1)?)?;
    let mut command_results = Vec::new();
    for field in ret.iter().filter(|f| f.number == 2) {
        match &field.value {
            p::Value::Bytes(bytes) => {
                let mut at = 0;
                while at < bytes.len() {
                    command_results.push(signed_i32(p::read_varint(bytes, &mut at)?));
                }
            }
            p::Value::Varint(v) => command_results.push(signed_i32(*v)),
            _ => bail!("own_profile_unavailable"),
        }
    }
    ensure!(
        count == expected_count && command_results.len() == expected_count,
        "own_profile_unavailable"
    );
    let mut error_messages = Vec::new();
    for field in ret.iter().filter(|f| f.number == 3) {
        if let p::Value::Bytes(bytes) = &field.value {
            if let Ok(ef) = p::decode(bytes) {
                let title = optional_text(&ef, 1).unwrap_or_default();
                let content = optional_text(&ef, 2).unwrap_or_default();
                if !title.is_empty() || !content.is_empty() {
                    error_messages.push(if title.is_empty() {
                        content
                    } else if content.is_empty() {
                        title
                    } else {
                        format!("{title}: {content}")
                    });
                }
            }
        }
    }
    Ok(OwnProfileOplogReply {
        service_code,
        command_results,
        error_messages,
    })
}

/// Build one chunk request for CGI 157 (`uploadhdheadimg`, `UploadMode = 0`).
pub fn upload_hd_head_img_request(
    state: &AccountState,
    chunk: &AvatarUploadChunk,
) -> Result<Vec<u8>> {
    ensure!(!state.own_username.is_empty(), "invalid_own_profile_field");
    ensure!(
        chunk.total_len > 0
            && (chunk.total_len as usize) <= MAX_AVATAR_UPLOAD_BYTES
            && !chunk.data.is_empty()
            && chunk.data.len() <= AVATAR_UPLOAD_CHUNK_BYTES
            && chunk
                .start_pos
                .checked_add(u32::try_from(chunk.data.len())?)
                .is_some_and(|end| end <= chunk.total_len),
        "invalid_own_profile_image"
    );
    ensure!(
        chunk.md5_hex.len() == 32
            && chunk
                .md5_hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid_own_profile_image"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(chunk.total_len)),
        p::uint(3, u64::from(chunk.start_pos)),
        p::uint(4, u64::from(HEAD_IMG_TYPE_OWN)),
        p::bytes(5, &p::buffer(&chunk.data)),
        p::bytes(6, chunk.md5_hex.as_bytes()),
        p::bytes(7, state.own_username.as_bytes()),
        p::bytes(10, chunk.md5_hex.as_bytes()),
        p::uint(11, 0),
    ])
}

/// Decode a CGI 157 (`uploadhdheadimg`) reply.
pub fn decode_upload_hd_head_img(raw: &[u8]) -> Result<UploadedAvatar> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::UploadAvatar, p::base_code(&fields)?)?;
    Ok(UploadedAvatar {
        total_len: optional_u32(&fields, 2)?,
        start_pos: optional_u32(&fields, 3)?,
        final_md5: optional_text(&fields, 4)?,
        big_head_img_url: optional_text(&fields, 5)?,
        small_head_img_url: optional_text(&fields, 6)?,
    })
}

/// Build a CGI 168 (`getqrcode`) request for the account's own QR code.
/// When `reset` is true, sends `OpCode = 2` (revoke & rotate); otherwise `0`.
pub fn own_qr_code_request(
    state: &AccountState,
    style: OwnQrCodeStyle,
    reset: bool,
    current_url: Option<&str>,
) -> Result<Vec<u8>> {
    ensure!(!state.own_username.is_empty(), "invalid_own_profile_field");
    let mut parts = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &sk_string(&state.own_username)),
        p::uint(3, u64::from(style.as_wire())),
        p::uint(4, if reset { 2 } else { 0 }),
    ];
    if reset {
        if let Some(url) = current_url.filter(|u| !u.is_empty()) {
            ensure!(url.len() <= 2048, "invalid_own_profile_field");
            parts.push(p::bytes(5, &sk_string(url)));
        }
    }
    p::message(&parts)
}

/// Decode a CGI 168 (`getqrcode`) reply for the logged-in account.
pub fn decode_own_qr_code(raw: &[u8]) -> Result<OwnQrCode> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::OwnQrCode, p::base_code(&fields)?)?;
    let image = match p::optional_data(&fields, 2)? {
        Some(buf) => p::unbuffer(buf)?,
        None => Vec::new(),
    };
    ensure!(
        image.len() <= MAX_OWN_QR_IMAGE_BYTES,
        "own_qr_code_unavailable"
    );
    let url = p::optional_data(&fields, 9)?
        .map(|raw| std::str::from_utf8(raw).map(str::to_owned))
        .transpose()?
        .filter(|value| !value.is_empty());
    ensure!(
        !image.is_empty() || url.is_some(),
        "own_qr_code_unavailable"
    );
    Ok(OwnQrCode {
        image,
        url,
        style: optional_u32(&fields, 5).unwrap_or_default(),
        footer: optional_text(&fields, 6).unwrap_or_default(),
        revoke_id: optional_text(&fields, 7).unwrap_or_default(),
        revoke_wording: optional_text(&fields, 8).unwrap_or_default(),
        status: optional_u32(&fields, 12).unwrap_or_default(),
    })
}

#[cfg(test)]
#[path = "own_profile_tests.rs"]
mod tests;
