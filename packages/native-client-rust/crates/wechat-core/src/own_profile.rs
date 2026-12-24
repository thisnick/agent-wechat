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
#[path = "own_profile_projection.rs"]
pub(crate) mod projection;

use crate::own_profile_types::{
    apply_patch_to_proto, avatar_matches_urls, build_own_profile_view, contact_head_urls,
    map_media_prep_error, minimal_own_profile_view, scale_cover_offset, short_bytes_hash,
    validate_patch,
};
pub use crate::own_profile_types::{
    OwnCoverImage, OwnProfileCover, OwnProfileGender, OwnProfilePatchInput, OwnProfileRegion,
    OwnProfileView, OwnQrCodeStyle, OwnQrImage,
};
use crate::{blocking, Core};
use anyhow::{ensure, Context, Result};
use projection::{
    avatar_projection_jpeg_fallback, build_profile_oplogs, decode_own_profile_checked,
    decode_own_qr_image, wrap_if_unclassified,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use wechat_error::codes;
use wechat_profile::CachedBytes;
use wechat_protocol::own_profile::{self, OwnProfileGender as ProtoGender};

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
        let (view, _, _) = self.refresh_own_profile_with_urls(account, None).await?;
        Ok(view)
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

                // Mutation was accepted by WeChat: confirm via getprofile, but fall back
                // to the patched view if confirmation or projection fails.
                let confirmed = core.try_confirm_get_profile(&mut permit, &account, &fence);
                let _ = core.session_state(&account, &fence)?;
                let fresh = confirmed.unwrap_or_else(|| apply_patch_to_proto(&current, &patch));
                let fallback_offset = core
                    .load_own_profile_ext(&account)
                    .map(|e| e.cover_offset)
                    .unwrap_or(0);
                match core.project_own_profile(&account, &fresh, None, None) {
                    Ok(view) => Ok(view),
                    Err(_) => Ok(build_own_profile_view(
                        &account,
                        &fresh,
                        core.current_avatar_revision(
                            &account,
                            &fresh.username,
                            &fresh.big_head_img_url,
                            &fresh.small_head_img_url,
                            None,
                        ),
                        fallback_offset,
                        None,
                    )),
                }
            })
            .await
        })
        .await
    }

    /// Read the logged-in account's own avatar image bytes from official
    /// `head_image.db`, fetching and caching it from the server when absent or
    /// stale relative to the URL in official `contact.db`.
    pub async fn own_avatar(self: &Arc<Self>, account: &str) -> Result<CachedBytes> {
        let acc = account.to_owned();
        let core = self.clone();
        let (cached, contact_url) =
            blocking(move || -> Result<(Option<CachedBytes>, Option<String>)> {
                let Some(own) = core.own_username(&acc)? else {
                    return Ok((None, None));
                };
                let (big_url, small_url) = core
                    .read_self_contact_row(&acc, &own)?
                    .map(|c| contact_head_urls(&c))
                    .unwrap_or_default();
                let preferred = if !big_url.is_empty() {
                    Some(big_url.clone())
                } else if !small_url.is_empty() {
                    Some(small_url.clone())
                } else {
                    None
                };
                if let Some((cached_md5, bytes)) = core.read_self_avatar_with_md5(&acc, &own)? {
                    if avatar_matches_urls(&cached_md5, &big_url, &small_url) {
                        return Ok((Some(bytes), preferred));
                    }
                }
                Ok((None, preferred))
            })
            .await?;
        if let Some(bytes) = cached {
            return Ok(bytes);
        }

        // Only refresh `getprofile` when `contact.db` has no advertised avatar URL yet.
        let fallback_url = if contact_url.is_none() {
            let (_, live_big, live_small) =
                self.refresh_own_profile_with_urls(account, None).await?;
            if !live_big.is_empty() {
                Some(live_big)
            } else if !live_small.is_empty() {
                Some(live_small)
            } else {
                None
            }
        } else {
            None
        };

        self.session_request(account, "own_avatar_fetch", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let own = core.own_username(&account)?.context(codes::AUTH_REQUIRED)?;
                let (big_url, small_url) = core
                    .read_self_contact_row(&account, &own)?
                    .map(|c| contact_head_urls(&c))
                    .unwrap_or_default();
                let source_url = if !big_url.is_empty() {
                    big_url
                } else if !small_url.is_empty() {
                    small_url
                } else {
                    contact_url.or(fallback_url).unwrap_or_default()
                };
                ensure!(!source_url.is_empty(), codes::OWN_AVATAR_NOT_SET);
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let bytes = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?
                        .download_avatar(&mut state, &source_url)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                ensure!(!bytes.is_empty(), codes::OWN_AVATAR_NOT_SET);
                match core.write_own_avatar_projection(&account, &own, &source_url, &bytes) {
                    Ok(()) => core.avatar(&account, &own),
                    Err(error) if codes::PROFILE_WRITES_NOT_ENABLED.is(&error) => {
                        let inspection = wechat_media::inspect_image(&bytes)
                            .map_err(|err| err.context(codes::OWN_PROFILE_UNAVAILABLE))?;
                        Ok(CachedBytes {
                            media_type: inspection.content_type,
                            sha256: Sha256::digest(&bytes)
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect(),
                            bytes,
                            source_database: String::new(),
                            source_table: String::new(),
                        })
                    }
                    Err(error) => Err(error),
                }
            })
            .await
        })
        .await
    }

    /// Validate, prepare as a metadata-free JPEG or PNG, upload via CGI 157
    /// (`uploadhdheadimg`), and project the account's new avatar into official
    /// `head_image.db` and `contact.db`.
    pub async fn update_own_avatar(
        self: &Arc<Self>,
        account: &str,
        source_bytes: Vec<u8>,
    ) -> Result<OwnProfileView> {
        let (source_bytes, prepared) = blocking(move || {
            let prepared =
                wechat_media::prepare_avatar_image(&source_bytes).map_err(map_media_prep_error)?;
            Ok::<_, anyhow::Error>((source_bytes, prepared))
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
                let own_username = core.session_state(&account, &fence)?.own_username.clone();
                let (prev_big, prev_small) = core
                    .read_self_contact_row(&account, &own_username)
                    .ok()
                    .flatten()
                    .map(|c| contact_head_urls(&c))
                    .unwrap_or_default();
                let (uploaded, prepared) = core.upload_own_avatar_with_legacy_fallback(
                    &mut permit,
                    &account,
                    &fence,
                    &source_bytes,
                    prepared,
                )?;

                // Avatar is now accepted by WeChat: fetch and project the server-returned
                // JPEG or PNG (within 2 MiB, falling back to a bounded local JPEG if the
                // download fails or exceeds the cache cap) and treat confirmation errors
                // as non-fatal.
                let uploaded_url = if !uploaded.big_head_img_url.is_empty() {
                    uploaded.big_head_img_url.clone()
                } else {
                    uploaded.small_head_img_url.clone()
                };
                let downloaded_avatar = core.try_download_uploaded_avatar(
                    &mut permit,
                    &account,
                    &fence,
                    &uploaded_url,
                )?;
                let projected_bytes = match downloaded_avatar {
                    Some(bytes) => Some(bytes),
                    None => {
                        let fallback = permit.transfer(&core, &account, || {
                            Ok(avatar_projection_jpeg_fallback(&prepared))
                        })?;
                        let _ = core.session_state(&account, &fence)?;
                        fallback
                    }
                };
                if let Some(ref bytes) = projected_bytes {
                    let _ = core.write_own_avatar_projection(
                        &account,
                        &own_username,
                        &uploaded_url,
                        bytes,
                    );
                }

                let confirmed = core.try_confirm_get_profile(&mut permit, &account, &fence);
                let _ = core.session_state(&account, &fence)?;
                if let Some(mut fresh) = confirmed {
                    if !uploaded.big_head_img_url.is_empty()
                        && (fresh.big_head_img_url.is_empty() || fresh.big_head_img_url == prev_big)
                    {
                        fresh.big_head_img_url = uploaded.big_head_img_url;
                    }
                    if !uploaded.small_head_img_url.is_empty()
                        && (fresh.small_head_img_url.is_empty()
                            || fresh.small_head_img_url == prev_small)
                    {
                        fresh.small_head_img_url = uploaded.small_head_img_url;
                    }
                    let projected_bytes = core.resolve_confirmed_avatar_projection(
                        &mut permit,
                        &account,
                        &fence,
                        &uploaded_url,
                        &fresh,
                        projected_bytes,
                    )?;
                    let fallback_offset = core
                        .load_own_profile_ext(&account)
                        .map(|e| e.cover_offset)
                        .unwrap_or(0);
                    return Ok(core
                        .project_own_profile(&account, &fresh, projected_bytes.as_deref(), None)
                        .unwrap_or_else(|_| {
                            build_own_profile_view(
                                &account,
                                &fresh,
                                projected_bytes.as_deref().map(short_bytes_hash),
                                fallback_offset,
                                None,
                            )
                        }));
                }

                // Confirming getprofile failed after WeChat accepted the upload: update
                // existing contact.db URLs best-effort so head_image.db stays fresh.
                core.update_cached_contact_head_urls(
                    &account,
                    &own_username,
                    &uploaded.big_head_img_url,
                    &uploaded.small_head_img_url,
                );
                let _ = core
                    .store
                    .append_event(&account, &crate::ContactUpdatedEvent::of(&own_username));
                let rev = projected_bytes.as_deref().map(short_bytes_hash);
                let mut view = core
                    .read_cached_own_profile(&account)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| {
                        minimal_own_profile_view(
                            &account,
                            own_username,
                            rev.clone(),
                            OwnProfileCover::default(),
                        )
                    });
                view.avatar_available = true;
                view.avatar_revision = rev;
                Ok(view)
            })
            .await
        })
        .await
    }

    /// Read the logged-in account's Moments cover image bytes, serving cached
    /// bytes when the stored source URL still matches and fetching from WeChat
    /// on cache miss. Returns `OWN_COVER_NOT_SET` (404) when no custom cover is
    /// set.
    pub async fn own_cover(self: &Arc<Self>, account: &str) -> Result<OwnCoverImage> {
        let profile = self.own_profile(account, false).await?;
        ensure!(profile.cover.available, codes::OWN_COVER_NOT_SET);
        let acc = account.to_owned();
        let core = self.clone();
        if let Some(cached) = blocking(move || -> Result<Option<OwnCoverImage>> {
            let ext = core.load_own_profile_ext(&acc)?;
            ensure!(!ext.sns_bg_img_id.is_empty(), codes::OWN_COVER_NOT_SET);
            core.read_cached_own_cover(&acc, &ext.sns_bg_img_id)
        })
        .await?
        {
            return Ok(cached);
        }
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
                if let Some(cached) = core.read_cached_own_cover(&account, &ext.sns_bg_img_id)? {
                    return Ok(cached);
                }
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let bytes = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?
                        .download_own_cover(&mut state, &ext.sns_bg_img_id)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let inspection = wechat_media::inspect_image(&bytes)
                    .map_err(|err| err.context(codes::OWN_PROFILE_UNAVAILABLE))?;
                if core
                    .load_own_profile_ext(&account)
                    .is_ok_and(|current| current.sns_bg_img_id == ext.sns_bg_img_id)
                {
                    let _ = core.save_cached_own_cover(&account, &ext.sns_bg_img_id, &bytes);
                }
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
                let mut ext = core.load_own_profile_ext(&account).unwrap_or_default();
                let prev_obj_id = ext.sns_bg_object_id;
                let prev_url = ext.sns_bg_img_id.clone();
                let (mut state, expected, desired) = core.load_network_inputs(&account, &fence)?;
                let own_username = state.own_username.clone();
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

                // `mmsnspost` was accepted by WeChat: capture any cached profile fields
                // before clearing `synced_at`, then durably persist the new object id and
                // requested offset so a failed or lagging confirmation forces the next
                // profile/cover read to re-fetch `getprofile`.
                let cached_before = core.read_cached_own_profile(&account).ok().flatten();
                if new_obj_id != 0 {
                    ext.sns_bg_object_id = new_obj_id;
                }
                ext.cover_offset = offset_scaled;
                ext.synced_at = None;
                let _ = core.save_own_profile_ext(&account, &ext);
                let _ = core.clear_cached_own_cover(&account);

                let confirmed = core.try_confirm_get_profile(&mut permit, &account, &fence);
                let _ = core.session_state(&account, &fence)?;
                if let Some(mut fresh) = confirmed {
                    let lagged = new_obj_id != 0
                        && (fresh.moments.sns_bg_object_id == 0
                            || fresh.moments.sns_bg_object_id == prev_obj_id);
                    if lagged {
                        fresh.moments.sns_bg_object_id = new_obj_id;
                    }
                    let view = core
                        .project_own_profile(&account, &fresh, None, Some(offset_scaled))
                        .unwrap_or_else(|_| {
                            let mut view = build_own_profile_view(
                                &account,
                                &fresh,
                                core.current_avatar_revision(
                                    &account,
                                    &fresh.username,
                                    &fresh.big_head_img_url,
                                    &fresh.small_head_img_url,
                                    None,
                                ),
                                offset_scaled,
                                None,
                            );
                            view.cover.available = true;
                            if new_obj_id != 0 {
                                view.cover.object_id = Some(new_obj_id.to_string());
                            }
                            if view.cover.revision.is_none() {
                                view.cover.revision = Some(short_bytes_hash(&prepared.thumb.bytes));
                            }
                            view
                        });
                    if lagged {
                        if let Ok(mut lagged_ext) = core.load_own_profile_ext(&account) {
                            lagged_ext.synced_at = None;
                            let _ = core.save_own_profile_ext(&account, &lagged_ext);
                        }
                    } else if new_obj_id != 0
                        && fresh.moments.sns_bg_object_id == new_obj_id
                        && !fresh.moments.sns_bg_img_id.is_empty()
                        && fresh.moments.sns_bg_img_id != prev_url
                    {
                        let _ = core.save_cached_own_cover(
                            &account,
                            &fresh.moments.sns_bg_img_id,
                            &prepared.thumb.bytes,
                        );
                    }
                    return Ok(view);
                }

                // Confirming getprofile failed after accepted upload: return the accepted
                // cover metadata on top of the cached view so callers don't retry and post
                // a duplicate cover object.
                let accepted_cover = OwnProfileCover {
                    available: true,
                    object_id: (new_obj_id != 0).then(|| new_obj_id.to_string()),
                    offset: offset_scaled,
                    revision: Some(short_bytes_hash(&prepared.thumb.bytes)),
                };
                let mut view = cached_before.unwrap_or_else(|| {
                    minimal_own_profile_view(&account, own_username, None, accepted_cover.clone())
                });
                view.cover = accepted_cover;
                Ok(view)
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
                let own_username = state.own_username.clone();
                // Request `Style = 994` (WeChat's URL-only local-generation mode) for both
                // `classic` and `colorful`, matching official mobile clients so we render
                // monochrome and gradient styles locally instead of receiving WeChat's legacy
                // server-styled JPEG for `Style = 0`.
                let raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?.own_qr_code_raw(
                        &mut state,
                        wechat_protocol::own_profile::OwnQrCodeStyle::Colorful,
                        reset,
                        None,
                    )
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let avatar_bytes = if style == OwnQrCodeStyle::Colorful {
                    core.read_self_avatar_with_md5(&account, &own_username)
                        .ok()
                        .flatten()
                        .map(|(_, cached)| cached.bytes)
                } else {
                    None
                };
                drop(permit);
                decode_own_qr_image(&raw, style, avatar_bytes.as_deref())
            })
            .await
        })
        .await
    }

    async fn refresh_own_profile_with_urls(
        self: &Arc<Self>,
        account: &str,
        cover_offset: Option<i32>,
    ) -> Result<(OwnProfileView, String, String)> {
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
                let view = core.project_own_profile(&account, &profile, None, cover_offset)?;
                Ok((view, profile.big_head_img_url, profile.small_head_img_url))
            })
            .await
        })
        .await
    }
}

#[cfg(test)]
#[path = "own_profile_tests.rs"]
mod tests;
