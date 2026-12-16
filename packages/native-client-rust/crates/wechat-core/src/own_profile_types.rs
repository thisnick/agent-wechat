//! Public contract types and validation helpers for logged-in account personal profiles.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use wechat_error::codes;
use wechat_protocol::own_profile::{
    self, OwnProfileGender as ProtoGender, OwnQrCodeStyle as ProtoQrStyle, MAX_NICKNAME_BYTES,
    MAX_PAT_SUFFIX_BYTES, MAX_REGION_PART_BYTES, MAX_SIGNATURE_UNITS,
};

/// Gender of the logged-in account's personal profile.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OwnProfileGender {
    /// Not set. Note: WeChat ignores clearing gender back to `unspecified` once set.
    #[default]
    Unspecified,
    /// Male.
    Male,
    /// Female.
    Female,
}

impl OwnProfileGender {
    pub(crate) fn from_proto(value: ProtoGender) -> Self {
        match value {
            ProtoGender::Unspecified => Self::Unspecified,
            ProtoGender::Male => Self::Male,
            ProtoGender::Female => Self::Female,
        }
    }

    pub(crate) fn from_sex_int(value: i64) -> Self {
        match value {
            1 => Self::Male,
            2 => Self::Female,
            _ => Self::Unspecified,
        }
    }

    pub(crate) fn to_proto(self) -> ProtoGender {
        match self {
            Self::Unspecified => ProtoGender::Unspecified,
            Self::Male => ProtoGender::Male,
            Self::Female => ProtoGender::Female,
        }
    }
}

/// Region fields on the logged-in account's personal profile.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnProfileRegion {
    /// Country code or label (empty when unset).
    #[serde(default)]
    pub country: String,
    /// Province or state (empty when unset).
    #[serde(default)]
    pub province: String,
    /// City (empty when unset).
    #[serde(default)]
    pub city: String,
}

/// Moments cover metadata for the logged-in account.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct OwnProfileCover {
    /// True when the account has a custom Moments cover image available to read.
    pub available: bool,
    /// WeChat `SnsObject` ID of the cover as a decimal string, when present.
    pub object_id: Option<String>,
    /// Vertical cover crop offset scaled by 10,000 (0 = centered).
    pub offset: i32,
    /// Stable revision hash that changes whenever the cover image changes.
    pub revision: Option<String>,
}

/// Personal profile of the logged-in account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OwnProfileView {
    /// Local daemon account ID.
    pub account_id: String,
    /// WeChat internal username (`wxid_...`).
    pub username: String,
    /// Custom WeChat ID, null when unset. Changing WeChat ID requires the mobile app.
    pub alias: Option<String>,
    /// Display nickname.
    pub nickname: String,
    /// Account gender (`unspecified`, `male`, or `female`).
    pub gender: OwnProfileGender,
    /// Account region (`country`, `province`, `city`).
    pub region: OwnProfileRegion,
    /// Personal signature / "What's Up" text (empty when unset).
    pub signature: String,
    /// Pat / "Tickle" suffix text (empty when unset).
    pub pat_suffix: String,
    /// Server pat-suffix version counter.
    pub pat_suffix_version: u32,
    /// True when an avatar image is available at `/v1/accounts/{a}/profile/avatar`.
    pub avatar_available: bool,
    /// Stable revision hash that changes when the avatar changes, for cache busting.
    pub avatar_revision: Option<String>,
    /// Moments cover availability and revision metadata.
    pub cover: OwnProfileCover,
    /// RFC 3339 timestamp of the last live `getprofile` sync, when known.
    pub synced_at: Option<String>,
}

/// Partial update payload for `PATCH /v1/accounts/{a}/profile`.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnProfilePatchInput {
    /// New display nickname (non-empty, up to 64 UTF-8 bytes).
    #[serde(default)]
    #[ts(optional)]
    pub nickname: Option<String>,
    /// New gender (`male` or `female`). Clearing back to `unspecified` once set is refused.
    #[serde(default)]
    #[ts(optional)]
    pub gender: Option<OwnProfileGender>,
    /// New region values (empty strings clear the region).
    #[serde(default)]
    #[ts(optional)]
    pub region: Option<OwnProfileRegion>,
    /// New personal signature / "What's Up" (up to 60 half-width units; empty clears).
    #[serde(default)]
    #[ts(optional)]
    pub signature: Option<String>,
    /// New pat / "Tickle" suffix (up to 16 UTF-8 bytes; empty clears).
    #[serde(default)]
    #[ts(optional)]
    pub pat_suffix: Option<String>,
}

/// Visual style for reading or resetting the account's own QR code.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OwnQrCodeStyle {
    /// Classic style (`Style = 0`).
    #[default]
    Classic,
    /// Colorful style (`Style = 994`).
    Colorful,
}

impl OwnQrCodeStyle {
    pub(crate) fn to_proto(self) -> ProtoQrStyle {
        match self {
            Self::Classic => ProtoQrStyle::Classic,
            Self::Colorful => ProtoQrStyle::Colorful,
        }
    }
}

/// Decoded own QR code ready to serve over HTTP or save from the CLI.
#[derive(Clone, Debug)]
pub struct OwnQrImage {
    /// Image bytes (`image/png`, `image/jpeg`, or `image/gif`).
    pub bytes: Vec<u8>,
    /// MIME type of `bytes`.
    pub media_type: &'static str,
    /// QR code link text (`https://u.wechat.com/...`), when WeChat returned one.
    pub url: Option<String>,
    /// Server-reported style ID.
    pub style: u32,
    /// Optional server footer wording.
    pub footer: String,
}

/// Own Moments cover image bytes ready to serve over HTTP.
#[derive(Clone, Debug)]
pub struct OwnCoverImage {
    /// Encoded image bytes.
    pub bytes: Vec<u8>,
    /// MIME type of `bytes`.
    pub media_type: String,
    /// Stable revision digest (SHA-256 hex prefix) for ETag / cache busting.
    pub revision: String,
}

/// Non-`contact.db` metadata from the latest `getprofile` response.
/// Settled contact columns (including `big_head_url` and `small_head_url`) live
/// exclusively in official `contact.db`, never in this sidecar record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwnProfileExtCache {
    pub(crate) pat_suffix: String,
    pub(crate) pat_suffix_version: u32,
    pub(crate) sns_bg_img_id: String,
    pub(crate) sns_bg_object_id: u64,
    pub(crate) cover_offset: i32,
    pub(crate) synced_at: Option<String>,
}

pub(crate) fn short_hash(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn short_bytes_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn md5_hex(bytes: &[u8]) -> String {
    wechat_protocol::crypto::md5(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn check_no_controls(value: &str, allow_newlines: bool) -> Result<()> {
    ensure!(
        value
            .chars()
            .all(|c| !c.is_control() || (allow_newlines && matches!(c, '\n' | '\r' | '\t'))),
        codes::INVALID_OWN_PROFILE_FIELD
    );
    Ok(())
}

pub(crate) fn validate_patch(patch: &OwnProfilePatchInput) -> Result<()> {
    ensure!(
        patch.nickname.is_some()
            || patch.gender.is_some()
            || patch.region.is_some()
            || patch.signature.is_some()
            || patch.pat_suffix.is_some(),
        codes::NO_OWN_PROFILE_CHANGE
    );
    if let Some(nickname) = &patch.nickname {
        ensure!(
            !nickname.trim().is_empty() && nickname.len() <= MAX_NICKNAME_BYTES,
            codes::INVALID_OWN_PROFILE_FIELD
        );
        check_no_controls(nickname, false)?;
    }
    if let Some(signature) = &patch.signature {
        ensure!(
            own_profile::signature_display_units(signature) <= MAX_SIGNATURE_UNITS,
            codes::INVALID_OWN_PROFILE_FIELD
        );
        check_no_controls(signature, true)?;
    }
    if let Some(pat_suffix) = &patch.pat_suffix {
        ensure!(
            pat_suffix.len() <= MAX_PAT_SUFFIX_BYTES,
            codes::INVALID_OWN_PROFILE_FIELD
        );
        check_no_controls(pat_suffix, false)?;
    }
    if let Some(region) = &patch.region {
        for part in [
            region.country.as_str(),
            region.province.as_str(),
            region.city.as_str(),
        ] {
            ensure!(
                part.len() <= MAX_REGION_PART_BYTES,
                codes::INVALID_OWN_PROFILE_FIELD
            );
            check_no_controls(part, false)?;
        }
    }
    Ok(())
}

pub(crate) fn map_media_prep_error(error: anyhow::Error) -> anyhow::Error {
    if codes::IMAGE_SIZE_LIMIT.is(&error) {
        return error;
    }
    error.context(codes::INVALID_OWN_PROFILE_IMAGE)
}

pub(crate) fn scale_cover_offset(offset: Option<f32>) -> Result<i32> {
    let value = offset.unwrap_or(0.0);
    ensure!(
        value.is_finite() && (-1.0..=1.0).contains(&value),
        codes::INVALID_OWN_PROFILE_FIELD
    );
    Ok((value * 10_000.0).round() as i32)
}

pub(crate) fn detect_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        _ => None,
    }
}

pub(crate) fn contact_head_urls(contact: &wechat_profile::Contact) -> (String, String) {
    let text = |key: &str| match contact.raw_fields.get(key) {
        Some(wechat_profile::SqlValue::Text(s)) => s.clone(),
        _ => String::new(),
    };
    (text("big_head_url"), text("small_head_url"))
}

pub(crate) fn avatar_matches_urls(cached_md5: &str, big_url: &str, small_url: &str) -> bool {
    if big_url.is_empty() && small_url.is_empty() {
        return true;
    }
    (!big_url.is_empty() && cached_md5.eq_ignore_ascii_case(&md5_hex(big_url.as_bytes())))
        || (!small_url.is_empty()
            && cached_md5.eq_ignore_ascii_case(&md5_hex(small_url.as_bytes())))
}

pub(crate) fn apply_patch_to_proto(
    current: &own_profile::OwnProfile,
    patch: &OwnProfilePatchInput,
) -> own_profile::OwnProfile {
    let mut next = current.clone();
    if let Some(nickname) = &patch.nickname {
        next.nickname = nickname.clone();
    }
    if let Some(gender) = patch.gender {
        next.gender = gender.to_proto();
    }
    if let Some(region) = &patch.region {
        next.country = region.country.clone();
        next.province = region.province.clone();
        next.city = region.city.clone();
    }
    if let Some(signature) = &patch.signature {
        next.signature = signature.clone();
    }
    if let Some(pat_suffix) = &patch.pat_suffix {
        if pat_suffix != &next.pat_suffix {
            next.pat_suffix = pat_suffix.clone();
            next.pat_suffix_version = next.pat_suffix_version.saturating_add(1);
        }
    }
    next
}

pub(crate) fn build_own_profile_view(
    account: &str,
    profile: &own_profile::OwnProfile,
    avatar_revision: Option<String>,
    cover_offset: i32,
    synced_at: Option<String>,
) -> OwnProfileView {
    let avatar_available = avatar_revision.is_some();
    let cover_available = !profile.moments.sns_bg_img_id.is_empty();
    OwnProfileView {
        account_id: account.to_owned(),
        username: profile.username.clone(),
        alias: (!profile.alias.is_empty()).then(|| profile.alias.clone()),
        nickname: profile.nickname.clone(),
        gender: OwnProfileGender::from_proto(profile.gender),
        region: OwnProfileRegion {
            country: profile.country.clone(),
            province: profile.province.clone(),
            city: profile.city.clone(),
        },
        signature: profile.signature.clone(),
        pat_suffix: profile.pat_suffix.clone(),
        pat_suffix_version: profile.pat_suffix_version,
        avatar_available,
        avatar_revision,
        cover: OwnProfileCover {
            available: cover_available,
            object_id: (profile.moments.sns_bg_object_id != 0)
                .then(|| profile.moments.sns_bg_object_id.to_string()),
            offset: cover_offset,
            revision: cover_available.then(|| short_hash(&profile.moments.sns_bg_img_id)),
        },
        synced_at,
    }
}

pub(crate) fn minimal_own_profile_view(
    account: &str,
    username: String,
    avatar_revision: Option<String>,
    cover: OwnProfileCover,
) -> OwnProfileView {
    OwnProfileView {
        account_id: account.to_owned(),
        username,
        alias: None,
        nickname: String::new(),
        gender: OwnProfileGender::Unspecified,
        region: OwnProfileRegion::default(),
        signature: String::new(),
        pat_suffix: String::new(),
        pat_suffix_version: 0,
        avatar_available: avatar_revision.is_some(),
        avatar_revision,
        cover,
        synced_at: None,
    }
}
