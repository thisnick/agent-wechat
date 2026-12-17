//! Official profile projection (`contact.db`, `head_image.db`), sidecar
//! `own-profile-ext` helpers, oplog diffing, and response decoding for personal
//! profile operations.
use crate::own_profile_types::{
    avatar_matches_urls, build_own_profile_view, contact_head_urls, detect_image_media_type,
    map_media_prep_error, md5_hex, short_bytes_hash, short_hash, OwnCoverImage, OwnProfileCover,
    OwnProfileExtCache, OwnProfileGender, OwnProfilePatchInput, OwnProfileRegion, OwnProfileView,
    OwnQrCodeStyle, OwnQrImage,
};
use crate::Core;
use anyhow::{Context, Result};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, ImageReader, Limits};
use std::io::Cursor;
use wechat_error::codes;
use wechat_profile::{AvatarProjection, CachedBytes, OwnProfileProjection};
use wechat_protocol::own_profile::{self, OwnProfile, OwnProfileOplog};

pub(super) const OWN_PROFILE_EXT_KEY: &str = "own-profile-ext";
pub(super) const OWN_COVER_CACHE_KEY: &str = "own-cover-cache";
const MAX_CACHED_OWN_COVER_BYTES: usize = 4 * 1024 * 1024;
const PROJECTION_FALLBACK_MAX_EDGE: u32 = 1440;
const PROJECTION_FALLBACK_TARGET_BYTES: usize = 512 * 1024;
const PROJECTION_FALLBACK_PRIMARY_QUALITY: u8 = 85;
const PROJECTION_FALLBACK_SECONDARY_QUALITY: u8 = 75;
const MAX_PROJECTED_AVATAR_BYTES: usize = 2 * 1024 * 1024;
const AVATAR_UPLOAD_REJECTED_RET: i32 = -2;

impl Core {
    pub(super) fn try_confirm_get_profile(
        &self,
        permit: &mut crate::account_network::AccountNetworkPermit,
        account: &str,
        fence: &crate::SessionFence,
    ) -> Option<OwnProfile> {
        let (mut state, expected, desired) = self.load_network_inputs(account, fence).ok()?;
        let raw = permit
            .transfer(self, account, || {
                self.account_upstream(account)?.own_profile_raw(&mut state)
            })
            .ok()?;
        let _ = self.save_network_state(account, &state, &expected, fence, desired.as_deref());
        decode_own_profile_checked(&raw).ok()
    }

    /// Upload a prepared avatar via CGI 157 (`uploadhdheadimg`). When WeChat
    /// rejects a `> 1440 px` or PNG payload with `ServiceRejected { code: -2 }`,
    /// re-check the logout/session fence, re-encode `source_bytes` as a legacy
    /// `<= 1440 px` JPEG off the account lock, and retry once.
    pub(super) fn upload_own_avatar_with_legacy_fallback(
        &self,
        permit: &mut crate::account_network::AccountNetworkPermit,
        account: &str,
        fence: &crate::SessionFence,
        source_bytes: &[u8],
        prepared: wechat_media::PreparedProfileImage,
    ) -> Result<(
        wechat_protocol::own_profile::UploadedAvatar,
        wechat_media::PreparedProfileImage,
    )> {
        let (mut state, expected, desired) = self.load_network_inputs(account, fence)?;
        let first = permit.transfer(self, account, || {
            self.account_upstream(account)?
                .upload_own_avatar(&mut state, &prepared.bytes)
        });
        match first {
            Ok(uploaded) => {
                self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
                return Ok((uploaded, prepared));
            }
            Err(err) => {
                let rejected_minus_two =
                    wechat_protocol::ServiceRejected::find(&err).is_some_and(|rejected| {
                        rejected.service == wechat_protocol::Service::UploadAvatar
                            && rejected.code == AVATAR_UPLOAD_REJECTED_RET
                    });
                let is_png = prepared.bytes.starts_with(b"\x89PNG\r\n\x1a\n");
                let exceeds_legacy_edge =
                    prepared.width.max(prepared.height) > wechat_media::MAX_LEGACY_AVATAR_EDGE;
                if !rejected_minus_two || (!is_png && !exceeds_legacy_edge) {
                    return Err(wrap_if_unclassified(err, codes::OWN_AVATAR_UPLOAD_FAILED));
                }
                // Re-check logout/session fence and persist any rotated cookie
                // before re-encoding and issuing the legacy fallback retry.
                self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
            }
        }

        let legacy = permit.transfer(self, account, || {
            wechat_media::prepare_legacy_avatar_jpeg(source_bytes).map_err(map_media_prep_error)
        })?;
        let (mut state, expected, desired) = self.load_network_inputs(account, fence)?;
        let uploaded = permit
            .transfer(self, account, || {
                self.account_upstream(account)?
                    .upload_own_avatar(&mut state, &legacy.bytes)
            })
            .map_err(|err| wrap_if_unclassified(err, codes::OWN_AVATAR_UPLOAD_FAILED))?;
        self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
        Ok((uploaded, legacy))
    }

    /// Best-effort fetch of the server-returned JPEG or PNG avatar at `url`
    /// after an accepted upload so `head_image.db` caches the official server
    /// image verbatim (within [`MAX_PROJECTED_AVATAR_BYTES`]). Re-checks the
    /// session fence after releasing the account lock so a concurrent logout or
    /// re-login aborts before any local profile write.
    pub(super) fn try_download_uploaded_avatar(
        &self,
        permit: &mut crate::account_network::AccountNetworkPermit,
        account: &str,
        fence: &crate::SessionFence,
        url: &str,
    ) -> Result<Option<Vec<u8>>> {
        if url.is_empty() {
            return Ok(None);
        }
        let (mut state, _, _) = self.load_network_inputs(account, fence)?;
        let download = permit.transfer(self, account, || {
            self.account_upstream(account)?
                .download_avatar(&mut state, url)
        });
        // Re-check logout/session fence after releasing `lock_account`.
        // CDN avatar downloads are read-only so `account-state` does not need rewriting.
        let _ = self.session_state(account, fence)?;
        let Ok(bytes) = download else {
            return Ok(None);
        };
        if bytes.is_empty() || bytes.len() > MAX_PROJECTED_AVATAR_BYTES {
            return Ok(None);
        }
        let Ok(inspection) = wechat_media::inspect_image(&bytes) else {
            return Ok(None);
        };
        let supported = inspection.width > 0
            && inspection.height > 0
            && matches!(inspection.content_type.as_str(), "image/jpeg" | "image/png");
        Ok(supported.then_some(bytes))
    }

    /// Reconcile `fresh` profile avatar URLs after an accepted upload, fetching
    /// `fresh`'s URL when it differs from `uploaded_url` so `head_image.db` never
    /// stores stale or thumbnail bytes under `md5(fresh_url)`.
    pub(super) fn resolve_confirmed_avatar_projection(
        &self,
        permit: &mut crate::account_network::AccountNetworkPermit,
        account: &str,
        fence: &crate::SessionFence,
        uploaded_url: &str,
        fresh: &OwnProfile,
        projected_bytes: Option<Vec<u8>>,
    ) -> Result<Option<Vec<u8>>> {
        let fresh_url = if !fresh.big_head_img_url.is_empty() {
            fresh.big_head_img_url.as_str()
        } else {
            fresh.small_head_img_url.as_str()
        };
        if fresh_url.is_empty() || fresh_url == uploaded_url {
            return Ok(projected_bytes);
        }
        if let Some(server_avatar) =
            self.try_download_uploaded_avatar(permit, account, fence, fresh_url)?
        {
            return Ok(Some(server_avatar));
        }
        if !uploaded_url.is_empty() {
            // `fresh_url` differs from `uploaded_url` and could not be fetched;
            // let the next `own_avatar()` read fetch `fresh_url` rather than caching
            // `uploaded_url`'s bytes under `md5(fresh_url)`.
            return Ok(None);
        }
        Ok(projected_bytes)
    }

    pub(super) fn load_network_inputs(
        &self,
        account: &str,
        fence: &crate::SessionFence,
    ) -> Result<(wechat_protocol::AccountState, Vec<u8>, Option<Vec<u8>>)> {
        let state = self.session_state(account, fence)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        Ok((state, expected, desired))
    }

    pub(super) fn own_username(&self, account: &str) -> Result<Option<String>> {
        let _ = self.store.account(account)?;
        Ok(self.profile_username(account)?.filter(|u| !u.is_empty()))
    }

    pub(crate) fn load_own_profile_ext(&self, account: &str) -> Result<OwnProfileExtCache> {
        let Some(raw) = self.store.runtime(account, OWN_PROFILE_EXT_KEY)? else {
            return Ok(OwnProfileExtCache::default());
        };
        Ok(serde_json::from_slice(&raw).unwrap_or_default())
    }

    pub(crate) fn save_own_profile_ext(
        &self,
        account: &str,
        ext: &OwnProfileExtCache,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(ext)?;
        self.store
            .put_runtime(account, OWN_PROFILE_EXT_KEY, &bytes)?;
        if ext.sns_bg_img_id.is_empty() {
            let _ = self.clear_cached_own_cover(account);
        }
        Ok(())
    }

    pub(crate) fn read_cached_own_cover(
        &self,
        account: &str,
        expected_url: &str,
    ) -> Result<Option<OwnCoverImage>> {
        if expected_url.is_empty() {
            return Ok(None);
        }
        let Some(sealed) = self.store.runtime(account, OWN_COVER_CACHE_KEY)? else {
            return Ok(None);
        };
        let Ok(plain) = self
            .vault
            .open_record(account, OWN_COVER_CACHE_KEY, &sealed)
        else {
            return Ok(None);
        };
        if plain.len() < 4 {
            return Ok(None);
        }
        let url_len = u32::from_be_bytes([plain[0], plain[1], plain[2], plain[3]]) as usize;
        let body_start = match 4usize.checked_add(url_len) {
            Some(end) if end < plain.len() => end,
            _ => return Ok(None),
        };
        let Ok(url) = std::str::from_utf8(&plain[4..body_start]) else {
            return Ok(None);
        };
        if url != expected_url {
            return Ok(None);
        }
        let bytes = plain[body_start..].to_vec();
        if bytes.is_empty() || bytes.len() > MAX_CACHED_OWN_COVER_BYTES {
            return Ok(None);
        }
        let Ok(inspection) = wechat_media::inspect_image(&bytes) else {
            return Ok(None);
        };
        let revision = short_bytes_hash(&bytes);
        Ok(Some(OwnCoverImage {
            bytes,
            media_type: inspection.content_type,
            revision,
        }))
    }

    pub(crate) fn save_cached_own_cover(
        &self,
        account: &str,
        source_url: &str,
        bytes: &[u8],
    ) -> Result<()> {
        if source_url.is_empty() || bytes.is_empty() || bytes.len() > MAX_CACHED_OWN_COVER_BYTES {
            return Ok(());
        }
        let Ok(url_len) = u32::try_from(source_url.len()) else {
            return Ok(());
        };
        let mut plain = Vec::with_capacity(4 + source_url.len() + bytes.len());
        plain.extend_from_slice(&url_len.to_be_bytes());
        plain.extend_from_slice(source_url.as_bytes());
        plain.extend_from_slice(bytes);
        let sealed = self.vault.seal(account, OWN_COVER_CACHE_KEY, &plain)?;
        self.store
            .put_runtime(account, OWN_COVER_CACHE_KEY, &sealed)
    }

    pub(crate) fn clear_cached_own_cover(&self, account: &str) -> Result<()> {
        self.store.clear_runtime(account, OWN_COVER_CACHE_KEY)
    }

    pub(crate) fn read_self_avatar_with_md5(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Option<(String, CachedBytes)>> {
        let reader = match self.profile_reader_owned(account) {
            Ok(reader) => reader,
            Err(_) => return Ok(None),
        };
        match reader.avatar_with_md5(username) {
            Ok(pair) => Ok(Some(pair)),
            Err(wechat_profile::ProfileError::NotCached) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn current_avatar_revision(
        &self,
        account: &str,
        username: &str,
        big_url: &str,
        small_url: &str,
        fresh_bytes: Option<&[u8]>,
    ) -> Option<String> {
        if let Some(bytes) = fresh_bytes {
            return Some(short_bytes_hash(bytes));
        }
        if let Ok(Some((cached_md5, cached))) = self.read_self_avatar_with_md5(account, username) {
            if avatar_matches_urls(&cached_md5, big_url, small_url) {
                return Some(cached.sha256.chars().take(16).collect());
            }
        }
        let advertised = if !big_url.is_empty() {
            big_url
        } else {
            small_url
        };
        (!advertised.is_empty()).then(|| short_hash(advertised))
    }

    pub(crate) fn read_cached_own_profile(&self, account: &str) -> Result<Option<OwnProfileView>> {
        let ext = self.load_own_profile_ext(account)?;
        if ext.synced_at.is_none() {
            return Ok(None);
        }
        let Some(username) = self.own_username(account)? else {
            return Ok(None);
        };
        let Some(contact) = self.read_self_contact_row(account, &username)? else {
            return Ok(None);
        };
        let parsed = wechat_profile::contact_profile(&contact).unwrap_or_default();
        let (big_url, small_url) = contact_head_urls(&contact);
        let avatar_revision =
            self.current_avatar_revision(account, &username, &big_url, &small_url, None);
        let cover_available = !ext.sns_bg_img_id.is_empty();
        let cover = OwnProfileCover {
            available: cover_available,
            object_id: (ext.sns_bg_object_id != 0).then(|| ext.sns_bg_object_id.to_string()),
            offset: ext.cover_offset,
            revision: cover_available.then(|| short_hash(&ext.sns_bg_img_id)),
        };
        Ok(Some(OwnProfileView {
            account_id: account.to_owned(),
            username,
            alias: contact.alias.filter(|a| !a.is_empty()),
            nickname: contact.nickname.unwrap_or_default(),
            gender: OwnProfileGender::from_sex_int(parsed.sex),
            region: OwnProfileRegion {
                country: parsed.country.unwrap_or_default(),
                province: parsed.province.unwrap_or_default(),
                city: parsed.city.unwrap_or_default(),
            },
            signature: parsed.signature.unwrap_or_default(),
            pat_suffix: ext.pat_suffix,
            pat_suffix_version: ext.pat_suffix_version,
            avatar_available: avatar_revision.is_some(),
            avatar_revision,
            cover,
            synced_at: ext.synced_at,
        }))
    }

    pub(crate) fn read_self_contact_row(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Option<wechat_profile::Contact>> {
        let reader = match self.profile_reader_owned(account) {
            Ok(reader) => reader,
            Err(_) => return Ok(None),
        };
        match reader.contact(username) {
            Ok(contact) => Ok(Some(contact)),
            Err(wechat_profile::ProfileError::NotCached) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn invalidate_profile_reader(&self, account: &str) {
        if let Ok(mut readers) = self.profile_readers.lock() {
            readers.remove(account);
        }
    }

    pub(crate) fn write_own_avatar_projection(
        &self,
        account: &str,
        username: &str,
        source_url: &str,
        bytes: &[u8],
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, "own-avatar")?;
        let source_md5 = if !source_url.is_empty() {
            md5_hex(source_url.as_bytes())
        } else {
            md5_hex(bytes)
        };
        wechat_profile::apply_avatar_projection(
            &location,
            &keys,
            &AvatarProjection {
                username,
                source_url_md5: &source_md5,
                bytes,
                update_time: wechat_protocol::wire::unix_time()? as i64,
            },
            &options,
        )?;
        self.invalidate_profile_reader(account);
        Ok(())
    }

    pub(super) fn update_cached_contact_head_urls(
        &self,
        account: &str,
        username: &str,
        big_url: &str,
        small_url: &str,
    ) {
        if big_url.is_empty() && small_url.is_empty() {
            return;
        }
        let Ok(Some(contact)) = self.read_self_contact_row(account, username) else {
            return;
        };
        let Ok((location, keys)) = self.profile_location_keys(account) else {
            return;
        };
        let Ok(options) = self.write_options(account, "own-profile-avatar-url") else {
            return;
        };
        let parsed = wechat_profile::contact_profile(&contact).unwrap_or_default();
        let _ = wechat_profile::apply_own_profile_projection(
            &location,
            &keys,
            &OwnProfileProjection {
                username: username.to_owned(),
                nickname: contact.nickname.unwrap_or_default(),
                alias: contact.alias.unwrap_or_default(),
                sex: parsed.sex.clamp(0, 2) as u32,
                country: parsed.country.unwrap_or_default(),
                province: parsed.province.unwrap_or_default(),
                city: parsed.city.unwrap_or_default(),
                signature: parsed.signature.unwrap_or_default(),
                big_head_url: big_url.to_owned(),
                small_head_url: small_url.to_owned(),
            },
            &options,
        );
        self.invalidate_profile_reader(account);
    }

    pub(crate) fn project_own_profile(
        &self,
        account: &str,
        profile: &OwnProfile,
        new_avatar_bytes: Option<&[u8]>,
        new_cover_offset: Option<i32>,
    ) -> Result<OwnProfileView> {
        let prev_ext = self.load_own_profile_ext(account).unwrap_or_default();
        let mut projected = false;
        let mut contact_changed = false;
        if let Ok((location, keys)) = self.profile_location_keys(account) {
            match self.write_options(account, "own-profile") {
                Ok(options) => {
                    contact_changed = wechat_profile::apply_own_profile_projection(
                        &location,
                        &keys,
                        &OwnProfileProjection {
                            username: profile.username.clone(),
                            nickname: profile.nickname.clone(),
                            alias: profile.alias.clone(),
                            sex: profile.gender.as_wire(),
                            country: profile.country.clone(),
                            province: profile.province.clone(),
                            city: profile.city.clone(),
                            signature: profile.signature.clone(),
                            big_head_url: profile.big_head_img_url.clone(),
                            small_head_url: profile.small_head_img_url.clone(),
                        },
                        &options,
                    )?;
                    if let Some(bytes) = new_avatar_bytes {
                        let url = if !profile.big_head_img_url.is_empty() {
                            profile.big_head_img_url.as_str()
                        } else {
                            profile.small_head_img_url.as_str()
                        };
                        self.write_own_avatar_projection(account, &profile.username, url, bytes)?;
                        contact_changed = true;
                    } else {
                        self.invalidate_profile_reader(account);
                    }
                    projected = true;
                }
                Err(error) if codes::PROFILE_WRITES_NOT_ENABLED.is(&error) => {}
                Err(error) => return Err(error),
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let same_cover = if profile.moments.sns_bg_object_id != 0 && prev_ext.sns_bg_object_id != 0
        {
            prev_ext.sns_bg_object_id == profile.moments.sns_bg_object_id
        } else {
            !profile.moments.sns_bg_img_id.is_empty()
                && prev_ext.sns_bg_img_id == profile.moments.sns_bg_img_id
        };
        let cover_offset =
            new_cover_offset.unwrap_or(if same_cover { prev_ext.cover_offset } else { 0 });
        let ext = OwnProfileExtCache {
            pat_suffix: profile.pat_suffix.clone(),
            pat_suffix_version: profile.pat_suffix_version,
            sns_bg_img_id: profile.moments.sns_bg_img_id.clone(),
            sns_bg_object_id: profile.moments.sns_bg_object_id,
            cover_offset,
            synced_at: projected.then(|| now.clone()),
        };
        let ext_changed = ext.pat_suffix != prev_ext.pat_suffix
            || ext.pat_suffix_version != prev_ext.pat_suffix_version
            || ext.sns_bg_img_id != prev_ext.sns_bg_img_id
            || ext.sns_bg_object_id != prev_ext.sns_bg_object_id
            || ext.cover_offset != prev_ext.cover_offset;
        self.save_own_profile_ext(account, &ext)?;
        if ext.sns_bg_img_id != prev_ext.sns_bg_img_id {
            let _ = self.clear_cached_own_cover(account);
        }
        if contact_changed || ext_changed {
            let _ = self
                .store
                .append_event(account, &crate::ContactUpdatedEvent::of(&profile.username));
        }

        let avatar_revision = self.current_avatar_revision(
            account,
            &profile.username,
            &profile.big_head_img_url,
            &profile.small_head_img_url,
            new_avatar_bytes,
        );
        Ok(build_own_profile_view(
            account,
            profile,
            avatar_revision,
            cover_offset,
            Some(now),
        ))
    }
}

pub(super) fn avatar_projection_jpeg_fallback(
    prepared: &wechat_media::PreparedProfileImage,
) -> Option<Vec<u8>> {
    if prepared.bytes.starts_with(&[0xff, 0xd8, 0xff])
        && prepared.width.max(prepared.height) <= PROJECTION_FALLBACK_MAX_EDGE
        && prepared.bytes.len() <= PROJECTION_FALLBACK_TARGET_BYTES
    {
        return Some(prepared.bytes.clone());
    }
    let mut reader = ImageReader::new(Cursor::new(&prepared.bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let fitted = if img.width() > PROJECTION_FALLBACK_MAX_EDGE
        || img.height() > PROJECTION_FALLBACK_MAX_EDGE
    {
        img.resize(
            PROJECTION_FALLBACK_MAX_EDGE,
            PROJECTION_FALLBACK_MAX_EDGE,
            FilterType::Lanczos3,
        )
    } else {
        img
    };
    let rgb = fitted.to_rgb8();
    let encode = |quality: u8| -> Option<Vec<u8>> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&rgb)
            .ok()?;
        Some(out)
    };
    let mut jpeg = encode(PROJECTION_FALLBACK_PRIMARY_QUALITY)?;
    if jpeg.len() > PROJECTION_FALLBACK_TARGET_BYTES {
        jpeg = encode(PROJECTION_FALLBACK_SECONDARY_QUALITY)?;
    }
    Some(jpeg)
}

pub(super) fn wrap_if_unclassified(
    error: anyhow::Error,
    code: wechat_error::ErrorCode,
) -> anyhow::Error {
    if wechat_error::ErrorCode::of(&error).is_some()
        || wechat_protocol::is_session_rejected(&error)
        || wechat_protocol::AccountInterrupted::find(&error).is_some()
    {
        error
    } else {
        error.context(code)
    }
}

pub(super) fn decode_own_profile_checked(raw: &[u8]) -> Result<OwnProfile> {
    own_profile::decode_get_profile(raw)
        .map_err(|error| wrap_if_unclassified(error, codes::OWN_PROFILE_UNAVAILABLE))
}

pub(super) fn build_profile_oplogs(
    current: &OwnProfile,
    patch: &OwnProfilePatchInput,
) -> Vec<OwnProfileOplog> {
    let mut ops = Vec::new();
    if let Some(nickname) = &patch.nickname {
        if nickname != &current.nickname {
            ops.push(OwnProfileOplog::Nickname(nickname.clone()));
        }
    }
    let target_signature = patch.signature.as_deref().unwrap_or(&current.signature);
    if let Some(signature) = &patch.signature {
        if signature != &current.signature {
            ops.push(OwnProfileOplog::Signature(signature.clone()));
        }
    }
    let target_gender = patch
        .gender
        .map(OwnProfileGender::to_proto)
        .unwrap_or(current.gender);
    let (target_country, target_province, target_city) = match &patch.region {
        Some(region) => (
            region.country.as_str(),
            region.province.as_str(),
            region.city.as_str(),
        ),
        None => (
            current.country.as_str(),
            current.province.as_str(),
            current.city.as_str(),
        ),
    };
    let person_card_changed = target_gender != current.gender
        || target_country != current.country
        || target_province != current.province
        || target_city != current.city;
    if person_card_changed {
        ops.push(OwnProfileOplog::PersonCard {
            gender: target_gender,
            country: target_country.to_owned(),
            province: target_province.to_owned(),
            city: target_city.to_owned(),
            signature: target_signature.to_owned(),
            personal_card: current.personal_card.max(1),
        });
    }
    if let Some(pat_suffix) = &patch.pat_suffix {
        if pat_suffix != &current.pat_suffix {
            ops.push(OwnProfileOplog::PatSuffix(pat_suffix.clone()));
        }
    }
    ops
}

pub(super) fn decode_own_qr_image(
    raw: &[u8],
    style: OwnQrCodeStyle,
    avatar_bytes: Option<&[u8]>,
) -> Result<OwnQrImage> {
    let code = own_profile::decode_own_qr_code(raw)
        .map_err(|error| wrap_if_unclassified(error, codes::OWN_QR_CODE_UNAVAILABLE))?;
    let (bytes, media_type) = if let Some(url) = code.url.as_deref() {
        (
            crate::qr_image::own_qr_png(url, style, avatar_bytes)?,
            "image/png",
        )
    } else {
        let media_type =
            detect_image_media_type(&code.image).context(codes::OWN_QR_CODE_UNAVAILABLE)?;
        (code.image, media_type)
    };
    Ok(OwnQrImage {
        bytes,
        media_type,
        url: code.url,
        style: code.style,
        footer: code.footer,
    })
}
