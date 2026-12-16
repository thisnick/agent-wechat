//! Personal profile reads and mutations for the logged-in account:
//! nickname, gender, region, signature ("What's Up"), pat suffix ("Tickle"),
//! own avatar, Moments cover, and own QR code (read & reset).
//!
//! Settled profile columns (`nick_name`, `alias`, `big_head_url`, `small_head_url`,
//! `extra_buffer` sex/country/province/city/signature) and avatar bytes are
//! projected into the official `contact.db` and `head_image.db`. Only the small
//! `getprofile` fields absent from `contact.db` (`pat_suffix`, Moments cover
//! reference, cover offset and last sync time) live in the singleton sidecar
//! note `own-profile-ext`.
use crate::own_profile_types::{
    detect_image_media_type, map_media_prep_error, md5_hex, scale_cover_offset, short_bytes_hash,
    short_hash, validate_patch, OwnProfileExtCache,
};
pub use crate::own_profile_types::{
    OwnCoverImage, OwnProfileCover, OwnProfileGender, OwnProfilePatchInput, OwnProfileRegion,
    OwnProfileView, OwnQrCodeStyle, OwnQrImage,
};
use crate::{blocking, Core};
use anyhow::{ensure, Context, Result};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::{AvatarProjection, CachedBytes, OwnProfileProjection};
use wechat_protocol::own_profile::{
    self, OwnProfile, OwnProfileGender as ProtoGender, OwnProfileOplog,
};

const OWN_PROFILE_EXT_KEY: &str = "own-profile-ext";

impl Core {
    /// Read the logged-in account's personal profile. When `refresh` is false
    /// and a prior `getprofile` sync exists, reads settled fields from official
    /// `contact.db`/`head_image.db` plus non-DB metadata from `own-profile-ext`;
    /// otherwise refreshes live via `getprofile` (CGI 302) and projects it.
    pub async fn own_profile(
        self: &Arc<Self>,
        account: &str,
        refresh: bool,
    ) -> Result<OwnProfileView> {
        let account_owned = account.to_owned();
        if !refresh {
            let core = self.clone();
            let acc = account_owned.clone();
            if let Some(view) = blocking(move || core.read_cached_own_profile(&acc)).await? {
                return Ok(view);
            }
        }
        self.refresh_own_profile(account, None).await
    }

    /// Apply partial updates to the account's own nickname, gender, region,
    /// signature ("What's Up"), and/or pat suffix ("Tickle"), then re-read
    /// via `getprofile` and project the authoritative server result.
    pub async fn update_own_profile(
        self: &Arc<Self>,
        account: &str,
        patch: OwnProfilePatchInput,
    ) -> Result<OwnProfileView> {
        validate_patch(&patch)?;
        self.session_request(account, "own_profile_update", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let current_raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_profile_raw(&mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let current = decode_own_profile_checked(&current_raw)?;

                if let Some(target_gender) = patch.gender {
                    ensure!(
                        !(target_gender == OwnProfileGender::Unspecified
                            && current.gender != ProtoGender::Unspecified),
                        codes::GENDER_CANNOT_BE_CLEARED
                    );
                }

                let ops = build_profile_oplogs(&current, &patch);
                if !ops.is_empty() {
                    let (mut state, expected, desired) =
                        core.load_network_inputs(&account, &fence)?;
                    let reply_raw = permit.transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .own_profile_oplog_raw(&mut state, &ops)
                    })?;
                    core.save_network_state(
                        &account,
                        &state,
                        &expected,
                        &fence,
                        desired.as_deref(),
                    )?;
                    let reply = own_profile::decode_own_profile_oplog(&reply_raw, ops.len())
                        .map_err(|err| {
                            wrap_if_unclassified(err, codes::OWN_PROFILE_UPDATE_REJECTED)
                        })?;
                    ensure!(
                        reply.command_results.iter().all(|&r| r == 0),
                        codes::OWN_PROFILE_UPDATE_REJECTED
                    );
                }

                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let fresh_raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_profile_raw(&mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let fresh = decode_own_profile_checked(&fresh_raw)?;
                core.project_own_profile(&account, &fresh, None, None)
            })
            .await
        })
        .await
    }

    /// Read the logged-in account's own avatar image bytes from official
    /// `head_image.db`, fetching and caching it from the server when absent.
    pub async fn own_avatar(self: &Arc<Self>, account: &str) -> Result<CachedBytes> {
        let acc = account.to_owned();
        let core = self.clone();
        let (cached, has_advertised_url) =
            blocking(move || -> Result<(Option<CachedBytes>, bool)> {
                let ext = core.load_own_profile_ext(&acc)?;
                let has_url =
                    !ext.big_head_img_url.is_empty() || !ext.small_head_img_url.is_empty();
                let Some(own) = core.own_username(&acc)? else {
                    return Ok((None, has_url));
                };
                let avatar_bytes_fresh = ext.big_head_img_url.is_empty()
                    || ext.projected_avatar_url == ext.big_head_img_url;
                if !avatar_bytes_fresh {
                    return Ok((None, has_url));
                }
                match core.avatar(&acc, &own) {
                    Ok(bytes) => Ok((Some(bytes), has_url)),
                    Err(error)
                        if error
                            .downcast_ref::<wechat_profile::ProfileError>()
                            .is_some_and(|e| {
                                matches!(e, wechat_profile::ProfileError::NotCached)
                            }) =>
                    {
                        Ok((None, has_url))
                    }
                    Err(error) => Err(error),
                }
            })
            .await?;
        if let Some(bytes) = cached {
            return Ok(bytes);
        }

        // Refresh `getprofile` when no avatar URL is known yet.
        if !has_advertised_url {
            let _ = self.refresh_own_profile(account, None).await?;
        }
        self.session_request(account, "own_avatar_fetch", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let mut ext = core.load_own_profile_ext(&account)?;
                let own = core.own_username(&account)?.context(codes::AUTH_REQUIRED)?;
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let source_url = if !ext.big_head_img_url.is_empty() {
                    ext.big_head_img_url.clone()
                } else {
                    ext.small_head_img_url.clone()
                };
                ensure!(!source_url.is_empty(), codes::AVATAR_NOT_ADVERTISED);
                let bytes = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?
                        .download_avatar(&mut state, &source_url)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                ensure!(!bytes.is_empty(), codes::AVATAR_NOT_ADVERTISED);
                core.write_own_avatar_projection(&account, &own, &source_url, &bytes)?;
                ext.projected_avatar_url = if !ext.big_head_img_url.is_empty() {
                    ext.big_head_img_url.clone()
                } else {
                    source_url
                };
                core.save_own_profile_ext(&account, &ext)?;
                core.avatar(&account, &own)
            })
            .await
        })
        .await
    }

    /// Validate, prepare as a metadata-free JPEG, upload via CGI 157
    /// (`uploadhdheadimg`), and project the account's new avatar into official
    /// `head_image.db` and `contact.db`.
    pub async fn update_own_avatar(
        self: &Arc<Self>,
        account: &str,
        source_bytes: Vec<u8>,
    ) -> Result<OwnProfileView> {
        let prepared = blocking(move || {
            wechat_media::prepare_avatar_image(&source_bytes).map_err(map_media_prep_error)
        })
        .await?;
        self.session_request(account, "own_avatar_upload", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let uploaded = permit
                    .transfer(&core, &account, || {
                        core.account_upstream(&account)?
                            .upload_own_avatar(&mut state, &prepared.bytes)
                    })
                    .map_err(|err| wrap_if_unclassified(err, codes::OWN_AVATAR_UPLOAD_FAILED))?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;

                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let fresh_raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_profile_raw(&mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let mut fresh = decode_own_profile_checked(&fresh_raw)?;
                if fresh.big_head_img_url.is_empty() && !uploaded.big_head_img_url.is_empty() {
                    fresh.big_head_img_url = uploaded.big_head_img_url;
                }
                if fresh.small_head_img_url.is_empty() && !uploaded.small_head_img_url.is_empty() {
                    fresh.small_head_img_url = uploaded.small_head_img_url;
                }
                core.project_own_profile(&account, &fresh, Some(&prepared.bytes), None)
            })
            .await
        })
        .await
    }

    /// Read the logged-in account's Moments cover image bytes. Returns
    /// `OWN_COVER_NOT_SET` (404) when the account has no custom cover set.
    pub async fn own_cover(self: &Arc<Self>, account: &str) -> Result<OwnCoverImage> {
        let profile = self.own_profile(account, false).await?;
        ensure!(profile.cover.available, codes::OWN_COVER_NOT_SET);
        self.session_request(account, "own_cover_fetch", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let ext = core.load_own_profile_ext(&account)?;
                ensure!(!ext.sns_bg_img_id.is_empty(), codes::OWN_COVER_NOT_SET);
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let bytes = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?
                        .download_own_cover(&mut state, &ext.sns_bg_img_id)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let inspection = wechat_media::inspect_image(&bytes)
                    .map_err(|err| err.context(codes::OWN_PROFILE_UNAVAILABLE))?;
                let revision = short_bytes_hash(&bytes);
                Ok(OwnCoverImage {
                    bytes,
                    media_type: inspection.content_type,
                    revision,
                })
            })
            .await
        })
        .await
    }

    /// Validate, prepare preview + full JPEGs, upload to Moments CDN (`20201`),
    /// and publish as a `contentStyle=7` Moments cover (`mmsnspost`).
    pub async fn update_own_cover(
        self: &Arc<Self>,
        account: &str,
        source_bytes: Vec<u8>,
        offset: Option<f32>,
    ) -> Result<OwnProfileView> {
        let offset_scaled = scale_cover_offset(offset)?;
        let prepared = blocking(move || {
            wechat_media::prepare_moments_cover_image(&source_bytes).map_err(map_media_prep_error)
        })
        .await?;
        self.session_request(account, "own_cover_upload", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let new_obj_id = permit
                    .transfer(&core, &account, || {
                        core.account_upstream(&account)?.upload_own_cover(
                            &mut state,
                            &prepared,
                            offset_scaled,
                        )
                    })
                    .map_err(|err| wrap_if_unclassified(err, codes::OWN_COVER_UPLOAD_FAILED))?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;

                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let fresh_raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_profile_raw(&mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let mut fresh = decode_own_profile_checked(&fresh_raw)?;
                if fresh.moments.sns_bg_object_id == 0 && new_obj_id != 0 {
                    fresh.moments.sns_bg_object_id = new_obj_id;
                }
                core.project_own_profile(&account, &fresh, None, Some(offset_scaled))
            })
            .await
        })
        .await
    }

    /// Read or reset (`reset = true`) the logged-in account's own QR code via
    /// CGI 168 (`getqrcode`). Nothing is stored locally.
    pub async fn own_qr_code(
        self: &Arc<Self>,
        account: &str,
        style: OwnQrCodeStyle,
        reset: bool,
    ) -> Result<OwnQrImage> {
        self.session_request(account, "own_qr_code", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_qr_code_raw(
                        &mut state,
                        style.to_proto(),
                        reset,
                        None,
                    )
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                decode_own_qr_image(&raw)
            })
            .await
        })
        .await
    }

    async fn refresh_own_profile(
        self: &Arc<Self>,
        account: &str,
        cover_offset: Option<i32>,
    ) -> Result<OwnProfileView> {
        self.session_request(account, "own_profile_read", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_profile_raw(&mut state)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let profile = decode_own_profile_checked(&raw)?;
                core.project_own_profile(&account, &profile, None, cover_offset)
            })
            .await
        })
        .await
    }

    fn load_network_inputs(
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

    fn own_username(&self, account: &str) -> Result<Option<String>> {
        let _ = self.store.account(account)?;
        Ok(self.profile_username(account)?.filter(|u| !u.is_empty()))
    }

    fn load_own_profile_ext(&self, account: &str) -> Result<OwnProfileExtCache> {
        let Some(raw) = self.store.runtime(account, OWN_PROFILE_EXT_KEY)? else {
            return Ok(OwnProfileExtCache::default());
        };
        Ok(serde_json::from_slice(&raw).unwrap_or_default())
    }

    fn save_own_profile_ext(&self, account: &str, ext: &OwnProfileExtCache) -> Result<()> {
        let bytes = serde_json::to_vec(ext)?;
        self.store.put_runtime(account, OWN_PROFILE_EXT_KEY, &bytes)
    }

    fn read_cached_own_profile(&self, account: &str) -> Result<Option<OwnProfileView>> {
        let ext = self.load_own_profile_ext(account)?;
        if ext.synced_at.is_none() {
            return Ok(None);
        }
        let Some(username) = self.own_username(account)? else {
            return Ok(None);
        };
        let contact = self.read_self_contact_row(account, &username)?;
        let Some(contact) = contact else {
            return Ok(None);
        };
        let parsed = wechat_profile::contact_profile(&contact).unwrap_or_default();
        let cached_avatar = self.avatar(account, &username).ok();
        let big_url = contact
            .raw_fields
            .get("big_head_url")
            .and_then(|v| match v {
                wechat_profile::SqlValue::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .unwrap_or(&ext.big_head_img_url);
        let avatar_bytes_fresh = big_url.is_empty() || ext.projected_avatar_url == big_url;
        let avatar_available = cached_avatar.is_some() || !big_url.is_empty();
        let avatar_revision = if avatar_bytes_fresh {
            cached_avatar
                .as_ref()
                .map(|c| c.sha256.chars().take(16).collect())
                .or_else(|| (!big_url.is_empty()).then(|| short_hash(big_url)))
        } else {
            Some(short_hash(big_url))
        };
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
            avatar_available,
            avatar_revision,
            cover,
            synced_at: ext.synced_at,
        }))
    }

    fn read_self_contact_row(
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

    fn invalidate_profile_reader(&self, account: &str) {
        if let Ok(mut readers) = self.profile_readers.lock() {
            readers.remove(account);
        }
    }

    fn write_own_avatar_projection(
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

    fn project_own_profile(
        &self,
        account: &str,
        profile: &OwnProfile,
        new_avatar_bytes: Option<&[u8]>,
        new_cover_offset: Option<i32>,
    ) -> Result<OwnProfileView> {
        let prev_ext = self.load_own_profile_ext(account).unwrap_or_default();
        let prev_contact_big_url = self
            .read_self_contact_row(account, &profile.username)
            .ok()
            .flatten()
            .and_then(|c| match c.raw_fields.get("big_head_url") {
                Some(wechat_profile::SqlValue::Text(s)) => Some(s.clone()),
                _ => None,
            })
            .unwrap_or_default();

        let mut projected = false;
        let mut contact_changed = false;
        let mut avatar_written = false;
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
                        self.write_own_avatar_projection(
                            account,
                            &profile.username,
                            &profile.big_head_img_url,
                            bytes,
                        )?;
                        avatar_written = true;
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
        let cover_offset = new_cover_offset.unwrap_or_else(|| {
            if prev_ext.sns_bg_object_id == profile.moments.sns_bg_object_id
                && prev_ext.sns_bg_img_id == profile.moments.sns_bg_img_id
            {
                prev_ext.cover_offset
            } else {
                0
            }
        });
        let projected_avatar_url = if avatar_written {
            profile.big_head_img_url.clone()
        } else if !prev_ext.projected_avatar_url.is_empty() {
            prev_ext.projected_avatar_url.clone()
        } else if !profile.big_head_img_url.is_empty()
            && prev_contact_big_url == profile.big_head_img_url
            && self.avatar(account, &profile.username).is_ok()
        {
            profile.big_head_img_url.clone()
        } else {
            String::new()
        };
        let ext = OwnProfileExtCache {
            pat_suffix: profile.pat_suffix.clone(),
            pat_suffix_version: profile.pat_suffix_version,
            sns_bg_img_id: profile.moments.sns_bg_img_id.clone(),
            sns_bg_object_id: profile.moments.sns_bg_object_id,
            cover_offset,
            big_head_img_url: profile.big_head_img_url.clone(),
            small_head_img_url: profile.small_head_img_url.clone(),
            projected_avatar_url,
            synced_at: projected.then(|| now.clone()),
        };
        let ext_changed = ext.pat_suffix != prev_ext.pat_suffix
            || ext.pat_suffix_version != prev_ext.pat_suffix_version
            || ext.sns_bg_img_id != prev_ext.sns_bg_img_id
            || ext.sns_bg_object_id != prev_ext.sns_bg_object_id
            || ext.cover_offset != prev_ext.cover_offset
            || ext.big_head_img_url != prev_ext.big_head_img_url
            || ext.small_head_img_url != prev_ext.small_head_img_url;
        self.save_own_profile_ext(account, &ext)?;
        if contact_changed || ext_changed {
            let _ = self
                .store
                .append_event(account, &crate::ContactUpdatedEvent::of(&profile.username));
        }

        let avatar_bytes_fresh = profile.big_head_img_url.is_empty()
            || ext.projected_avatar_url == profile.big_head_img_url;
        let avatar_revision = new_avatar_bytes
            .map(short_bytes_hash)
            .or_else(|| {
                avatar_bytes_fresh
                    .then(|| {
                        self.avatar(account, &profile.username)
                            .ok()
                            .map(|c| c.sha256.chars().take(16).collect())
                    })
                    .flatten()
            })
            .or_else(|| {
                (!profile.big_head_img_url.is_empty())
                    .then(|| short_hash(&profile.big_head_img_url))
            });
        let avatar_available = avatar_revision.is_some();
        let cover_available = !profile.moments.sns_bg_img_id.is_empty();
        Ok(OwnProfileView {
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
            synced_at: Some(now),
        })
    }
}

fn wrap_if_unclassified(error: anyhow::Error, code: wechat_error::ErrorCode) -> anyhow::Error {
    if wechat_error::ErrorCode::of(&error).is_some()
        || wechat_protocol::is_session_rejected(&error)
        || wechat_protocol::AccountInterrupted::find(&error).is_some()
    {
        error
    } else {
        error.context(code)
    }
}

fn decode_own_profile_checked(raw: &[u8]) -> Result<OwnProfile> {
    own_profile::decode_get_profile(raw)
        .map_err(|error| wrap_if_unclassified(error, codes::OWN_PROFILE_UNAVAILABLE))
}

fn build_profile_oplogs(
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

fn decode_own_qr_image(raw: &[u8]) -> Result<OwnQrImage> {
    let code = own_profile::decode_own_qr_code(raw)
        .map_err(|error| wrap_if_unclassified(error, codes::OWN_QR_CODE_UNAVAILABLE))?;
    let (bytes, media_type) = if code.image.is_empty() {
        let url = code
            .url
            .as_deref()
            .context(codes::OWN_QR_CODE_UNAVAILABLE)?;
        (crate::qr_png(url)?, "image/png")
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

#[cfg(test)]
#[path = "own_profile_tests.rs"]
mod tests;
