//! Inline NewSync projection for own-profile server-push commands:
//!
//! - Command `1` (`ModUserInfo`): applies `BitFlag`-gated self-contact updates
//!   (`alias`, `nick_name`, and `extra_buffer` sex/country/province/city/signature)
//!   into `contact.db`.
//! - Command `35` (`ModUserImg`): updates self `big_head_url`/`small_head_url`
//!   (and `head_img_md5`) in `contact.db` and evicts stale `head_image.db` rows
//!   whose source-URL MD5 does not match the current/incoming URLs.
//! - Command `44` (`UserInfoExt`): updates present Moments cover (`SnsUserInfo`),
//!   `PatSuffix`/`PatSuffixVersion` in `own-profile-ext`, and any present avatar
//!   URLs in `contact.db`, preserving omitted fields and keeping `synced_at`
//!   unhydrated until an initial `getprofile` completes.
use super::*;
use crate::own_profile_types::{contact_head_urls, md5_hex};
use wechat_profile::OwnProfilePatch;
use wechat_protocol::own_profile::{
    decode_mod_user_img_sync, decode_mod_user_info_sync, decode_user_info_ext_sync,
    UserInfoExtMomentsSync,
};

fn malformed_own_profile_command(command: &SyncCommand) -> anyhow::Error {
    let mut blocked = command_blocker(command);
    blocked.reason = "invalid_sync_control_metadata";
    blocked.into()
}

fn push_url_md5(out: &mut Vec<String>, url: &str) {
    if !url.is_empty() {
        let digest = md5_hex(url.as_bytes());
        if !out.iter().any(|existing| existing == &digest) {
            out.push(digest);
        }
    }
}

fn cover_matches(
    prev_object_id: u64,
    prev_img_id: &str,
    next_object_id: u64,
    next_img_id: &str,
) -> bool {
    if next_object_id != 0 && prev_object_id != 0 {
        prev_object_id == next_object_id
    } else {
        !next_img_id.is_empty() && prev_img_id == next_img_id
    }
}

fn moments_has_cover_fields(moments: &UserInfoExtMomentsSync) -> bool {
    moments.sns_bg_img_id.is_some() || moments.sns_bg_object_id.is_some()
}

impl Core {
    /// Project NewSync command `1`, `35`, or `44` inline into official profile
    /// storage and `own-profile-ext`.
    pub(in super::super) fn apply_own_profile_sync_command(
        &self,
        step: SyncStep<'_>,
    ) -> Result<()> {
        let state = self.account_state(step.account)?;
        let own = &state.own_username;
        match step.command.id {
            1 => self.apply_mod_user_info_command(step, own),
            35 => self.apply_mod_user_img_command(step, own),
            44 => self.apply_user_info_ext_command(step, own),
            _ => Err(command_blocker(step.command).into()),
        }
    }

    fn finish_own_profile_sync(
        &self,
        step: SyncStep<'_>,
        own: &str,
        classification: &'static str,
        changed: bool,
        ext_already_touched: bool,
    ) -> Result<()> {
        let SyncStep {
            account,
            command: _,
            receipt,
            origin,
        } = step;
        if changed {
            if !ext_already_touched {
                self.touch_hydrated_own_profile_sync_time(account)?;
            }
            self.store.append_event_once(
                account,
                &format!("contact:{receipt}"),
                &crate::ContactUpdatedEvent {
                    origin: Some(origin.to_owned()),
                    source: Some(crate::ContactChangeSource::RemoteSync),
                    ..crate::ContactUpdatedEvent::of(own)
                },
            )?;
        } else {
            self.count_sync(crate::SyncWork::ControlObserved {
                projection: crate::ControlProjection::NoChange,
                classification,
            });
        }
        self.store.put_runtime(account, receipt, b"1")?;
        Ok(())
    }

    fn touch_hydrated_own_profile_sync_time(&self, account: &str) -> Result<()> {
        let mut ext = self.load_own_profile_ext(account)?;
        if ext.synced_at.is_some() {
            ext.synced_at = Some(chrono::Utc::now().to_rfc3339());
            self.save_own_profile_ext(account, &ext)?;
        }
        Ok(())
    }

    fn apply_self_contact_patch_and_avatar_invalidation(
        &self,
        account: &str,
        receipt: &str,
        patch: &OwnProfilePatch,
    ) -> Result<bool> {
        let options = self.write_options(account, receipt)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let outcome = wechat_profile::apply_own_profile_patch(&location, &keys, patch, &options)?;
        let has_incoming_avatar_url = patch.big_head_url.as_deref().is_some_and(|u| !u.is_empty())
            || patch
                .small_head_url
                .as_deref()
                .is_some_and(|u| !u.is_empty());
        let mut avatar_cleared = false;
        if has_incoming_avatar_url {
            let mut expected = Vec::new();
            if let Some(url) = patch.big_head_url.as_deref() {
                push_url_md5(&mut expected, url);
            }
            if let Some(url) = patch.small_head_url.as_deref() {
                push_url_md5(&mut expected, url);
            }
            // When contact.db already held the incoming URL (e.g. crash replay after
            // contact.db commit, or a prior getprofile refresh), also include the
            // stored URLs so a valid cached avatar is kept while any stale row is
            // still evicted.
            if !outcome.avatar_url_changed {
                if let Ok(Some(contact)) = self.read_self_contact_row(account, &patch.username) {
                    let (stored_big, stored_small) = contact_head_urls(&contact);
                    push_url_md5(&mut expected, &stored_big);
                    push_url_md5(&mut expected, &stored_small);
                }
            }
            let expected_refs: Vec<&str> = expected.iter().map(String::as_str).collect();
            avatar_cleared = wechat_profile::apply_clear_stale_avatar_projection(
                &location,
                &keys,
                &patch.username,
                &expected_refs,
                &options,
            )?;
        }
        if outcome.changed || avatar_cleared {
            self.invalidate_profile_reader(account);
        }
        Ok(outcome.changed || avatar_cleared)
    }

    fn apply_mod_user_info_command(&self, step: SyncStep<'_>, own: &str) -> Result<()> {
        let parsed = decode_mod_user_info_sync(&step.command.payload)
            .map_err(|_| malformed_own_profile_command(step.command))?;
        if !parsed.username.is_empty() && parsed.username != own {
            return Err(malformed_own_profile_command(step.command));
        }
        self.retain_control_raw(step.account, step.command, step.receipt)?;
        if parsed.nickname.is_none() && parsed.alias.is_none() && parsed.person_card.is_none() {
            return self.finish_own_profile_sync(step, own, "mod_user_info", false, false);
        }
        let mut patch = OwnProfilePatch {
            username: own.to_owned(),
            nickname: parsed.nickname,
            alias: parsed.alias,
            ..Default::default()
        };
        if let Some(card) = parsed.person_card {
            patch.sex = Some(card.gender.as_wire());
            patch.country = Some(card.country);
            patch.province = Some(card.province);
            patch.city = Some(card.city);
            patch.signature = Some(card.signature);
        }
        let changed = self.apply_self_contact_patch_and_avatar_invalidation(
            step.account,
            step.receipt,
            &patch,
        )?;
        self.finish_own_profile_sync(step, own, "mod_user_info", changed, false)
    }

    fn apply_mod_user_img_command(&self, step: SyncStep<'_>, own: &str) -> Result<()> {
        let parsed = decode_mod_user_img_sync(&step.command.payload)
            .map_err(|_| malformed_own_profile_command(step.command))?;
        self.retain_control_raw(step.account, step.command, step.receipt)?;
        if parsed.big_head_img_url.is_empty() && parsed.small_head_img_url.is_empty() {
            return self.finish_own_profile_sync(step, own, "mod_user_image", false, false);
        }
        let patch = OwnProfilePatch {
            username: own.to_owned(),
            big_head_url: (!parsed.big_head_img_url.is_empty()).then_some(parsed.big_head_img_url),
            small_head_url: (!parsed.small_head_img_url.is_empty())
                .then_some(parsed.small_head_img_url),
            head_img_md5: (!parsed.img_md5.is_empty()).then_some(parsed.img_md5),
            ..Default::default()
        };
        let changed = self.apply_self_contact_patch_and_avatar_invalidation(
            step.account,
            step.receipt,
            &patch,
        )?;
        self.finish_own_profile_sync(step, own, "mod_user_image", changed, false)
    }

    fn apply_user_info_ext_command(&self, step: SyncStep<'_>, own: &str) -> Result<()> {
        let parsed = decode_user_info_ext_sync(&step.command.payload)
            .map_err(|_| malformed_own_profile_command(step.command))?;
        self.retain_control_raw(step.account, step.command, step.receipt)?;
        let has_head_urls =
            parsed.big_head_img_url.is_some() || parsed.small_head_img_url.is_some();
        let has_cover_fields = parsed
            .moments
            .as_ref()
            .is_some_and(moments_has_cover_fields);
        let has_ext_fields =
            has_cover_fields || parsed.pat_suffix.is_some() || parsed.pat_suffix_version.is_some();
        if !has_head_urls && !has_ext_fields {
            return self.finish_own_profile_sync(step, own, "user_info_ext", false, false);
        }
        let contact_changed = if has_head_urls {
            let patch = OwnProfilePatch {
                username: own.to_owned(),
                big_head_url: parsed.big_head_img_url,
                small_head_url: parsed.small_head_img_url,
                ..Default::default()
            };
            self.apply_self_contact_patch_and_avatar_invalidation(
                step.account,
                step.receipt,
                &patch,
            )?
        } else {
            false
        };
        let mut ext_changed = false;
        if has_ext_fields {
            let prev = self.load_own_profile_ext(step.account)?;
            let mut next = prev.clone();
            if let Some(moments) = parsed
                .moments
                .as_ref()
                .filter(|m| moments_has_cover_fields(m))
            {
                let next_img_id = moments
                    .sns_bg_img_id
                    .as_deref()
                    .unwrap_or(&prev.sns_bg_img_id);
                let next_object_id = moments.sns_bg_object_id.unwrap_or(prev.sns_bg_object_id);
                let same_cover = cover_matches(
                    prev.sns_bg_object_id,
                    &prev.sns_bg_img_id,
                    next_object_id,
                    next_img_id,
                );
                if let Some(img_id) = &moments.sns_bg_img_id {
                    next.sns_bg_img_id = img_id.clone();
                }
                if let Some(object_id) = moments.sns_bg_object_id {
                    next.sns_bg_object_id = object_id;
                }
                next.cover_offset = if same_cover { prev.cover_offset } else { 0 };
            }
            if let Some(pat_suffix) = parsed.pat_suffix {
                next.pat_suffix = pat_suffix;
            }
            if let Some(version) = parsed.pat_suffix_version {
                next.pat_suffix_version = version;
            }
            if next != prev {
                if next.synced_at.is_some() {
                    next.synced_at = Some(chrono::Utc::now().to_rfc3339());
                }
                self.save_own_profile_ext(step.account, &next)?;
                if next.sns_bg_img_id != prev.sns_bg_img_id {
                    let _ = self.clear_cached_own_cover(step.account);
                }
                ext_changed = true;
            }
        }
        self.finish_own_profile_sync(
            step,
            own,
            "user_info_ext",
            contact_changed || ext_changed,
            ext_changed,
        )
    }
}

#[cfg(test)]
#[path = "sync_own_profile_tests.rs"]
mod tests;
