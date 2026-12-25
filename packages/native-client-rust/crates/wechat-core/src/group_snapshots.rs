//! Group and thread changes the generic builder can't make alone. Pinning,
//! folding, muting a direct chat, and a group's remark or save-to-contacts setting
//! rewrite WeChat's current copy of a contact record, fetched by exact lookup
//! before submitting. A text announcement needs the clock and fresh IDs. Each
//! writes only its accepted change back to the profile.
use super::*;
use wechat_profile::{KeyFile, ProfileLocation, WriteOptions};
use wechat_protocol::ContactRecord;

type ProfileTarget<'a> = (&'a ProfileLocation, &'a KeyFile, &'a WriteOptions);

impl Core {
    /// WeChat's current copy of one contact or group, from an exact lookup.
    pub(super) fn current_contact_record(&self, account: &str, id: &str) -> Result<ContactRecord> {
        let mut reply = self.metadata_contact_reply(account, &[id.to_owned()])?;
        ensure!(
            reply.value.contacts.len() == 1
                && reply.value.contacts[0].username == id
                && reply.value.results.iter().all(|result| *result == 0),
            codes::CONTACT_SNAPSHOT_UNAVAILABLE
        );
        Ok(reply.value.contacts.remove(0))
    }

    /// Requests for an action built from the current contact record, or
    /// `None` for an action that needs no record.
    pub(super) fn snapshot_group_requests(
        &self,
        account: &str,
        action: &GroupMutation,
        pin_clear_folded_primary: &mut bool,
    ) -> Result<Option<Vec<GroupRpc>>> {
        Ok(Some(match action {
            GroupMutation::Pin { thread_id, pinned } => {
                let record = self.current_contact_record(account, thread_id)?;
                let requests = wechat_protocol::contact_pinning_requests(&record, *pinned)
                    .context(codes::THREAD_PINNING_UNAVAILABLE)?;
                let fields = p::decode(&record.raw)?;
                *pin_clear_folded_primary = *pinned
                    && if thread_id.ends_with("@chatroom") {
                        p::scalar(&fields, 8)? & 0x10000000 != 0
                    } else {
                        p::optional(&fields, 83)?.is_some() && p::scalar(&fields, 83)? & 0x80 != 0
                    };
                requests
            }
            GroupMutation::Fold { thread_id, folded } => {
                return self.fold_snapshot_requests(account, thread_id, *folded);
            }
            GroupMutation::Mute { thread_id, muted } if !thread_id.ends_with("@chatroom") => {
                let record = self.current_contact_record(account, thread_id)?;
                vec![wechat_protocol::contact_notification_request(
                    &record, *muted,
                )?]
            }
            GroupMutation::Remark { group_id, .. }
            | GroupMutation::SaveToContacts { group_id, .. } => {
                let record = self.current_contact_record(account, group_id)?;
                let request =
                    wechat_protocol::group_contact_request(&record, action).map_err(|error| {
                        // A group left from another device keeps its own code.
                        if codes::ORDINARY_GROUP_REQUIRED.is(&error) {
                            error
                        } else {
                            error.context(codes::GROUP_STATE_INCOMPLETE)
                        }
                    })?;
                vec![request]
            }
            GroupMutation::SetAnnouncement { group_id, .. } => {
                let state = self.account_state(account)?;
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
                let source = wechat_protocol::group_announcement_source_id(
                    group_id,
                    &state.own_username,
                    u64::try_from(now.as_micros())?,
                );
                let data = uuid::Uuid::new_v4().simple().to_string();
                let edit_time = u32::try_from(now.as_secs())?;
                vec![wechat_protocol::group_announcement_request(
                    &state, action, edit_time, &source, &data,
                )?]
            }
            _ => return Ok(None),
        }))
    }

    /// Write one accepted step of a record-based action to the profile.
    /// Returns false for an action that is projected elsewhere.
    pub(super) fn project_snapshot_step(
        &self,
        account: &str,
        (location, keys, options): ProfileTarget<'_>,
        attempt: &Attempt,
        receipts: &Receipts,
        rpc: &GroupRpc,
    ) -> Result<bool> {
        match &attempt.action {
            GroupMutation::Pin { thread_id, pinned } => {
                if rpc.opcode == Some(74) {
                    wechat_profile::apply_native_group_edit(
                        location,
                        keys,
                        thread_id,
                        NativeGroupEdit::Unfold {
                            own: attempt.own.clone(),
                        },
                        options,
                    )?;
                    return Ok(true);
                }
                ensure!(rpc.opcode == Some(2), codes::INVALID_PIN_RECEIPT);
                ensure!(
                    wechat_profile::apply_contact_pin_patch(
                        location,
                        keys,
                        thread_id,
                        *pinned,
                        attempt.pin_clear_folded_primary,
                        receipts
                            .pin_projection_time
                            .context(codes::PIN_PROJECTION_TIMESTAMP_MISSING)?,
                        options
                    )?
                    .is_some(),
                    codes::CONTACT_STATE_INCOMPLETE
                );
                // Oplog2 accepted the complete primary flag baseline from
                // the refreshed contact, including unrelated preferences.
                // Match that accepted record rather than restoring stale
                // bits from the pre-refresh local cache.
                let flag = sent_mod_contact_flag(rpc).context(codes::INVALID_PIN_RECEIPT)?;
                patch_contact(location, keys, options, thread_id, &[("flag", flag)])?;
                self.store
                    .clear_runtime(account, &format!("contact-pinning-unresolved:{thread_id}"))?;
            }
            GroupMutation::Fold { .. } => {
                let target = (location, keys, options);
                self.project_fold_step(target, attempt, receipts, rpc)?;
            }
            GroupMutation::Mute { thread_id, muted } if !thread_id.ends_with("@chatroom") => {
                let target = (location, keys, options);
                self.project_direct_mute(account, target, thread_id, *muted, rpc)?;
            }
            GroupMutation::Remark { group_id, remark } => {
                // The accepted write sent the phonetic fields empty, and the
                // official client keeps them empty after its own remark write.
                let mut fields = RawFields::new();
                fields.insert("remark".into(), SqlValue::Text(remark.clone()));
                for name in ["remark_pin_yin_initial", "remark_quan_pin"] {
                    fields.insert(name.into(), SqlValue::Text(String::new()));
                }
                wechat_profile::apply_contact_patch(
                    location,
                    keys,
                    &ContactProjection {
                        username: group_id.clone(),
                        fields,
                    },
                    options,
                )?;
            }
            GroupMutation::SaveToContacts { group_id, saved } => {
                // Change only bit 0x1 of the saved flags: pin and fold bits in
                // WeChat's copy may be newer than the profile, and those have
                // session effects that only their own projections apply. Linux
                // sets local_type 1 when saving and 3 when removing.
                let sent = sent_mod_contact_flag(rpc).context(codes::GROUP_STATE_INCOMPLETE)?;
                ensure!(sent & 1 == u32::from(*saved), codes::GROUP_STATE_INCOMPLETE);
                let contact = self.group_contact(account, group_id)?;
                let stored = contact
                    .raw_fields
                    .get("flag")
                    .and_then(|value| match value {
                        SqlValue::Integer(flag) => flag.parse::<u32>().ok(),
                        _ => None,
                    })
                    .context(codes::GROUP_STATE_INCOMPLETE)?;
                let flag = (stored & !1) | u32::from(*saved);
                let local_type = if *saved { 1 } else { 3 };
                let values = [("flag", flag), ("local_type", local_type)];
                patch_contact(location, keys, options, group_id, &values)?;
            }
            GroupMutation::SetAnnouncement { group_id, text } => {
                // Save what WeChat accepted in the columns a group refresh
                // fills from the announcement read; a later refresh replaces it.
                let fields = p::decode(&rpc.body)?;
                let xml = std::str::from_utf8(p::data(&fields, 5)?)?.to_owned();
                let edited = xml
                    .split_once("<edittime>")
                    .and_then(|(_, rest)| rest.split_once("</edittime>"))
                    .map(|(time, _)| time.to_owned())
                    .context(codes::GROUP_STATE_INCOMPLETE)?;
                let detail = [
                    ("username_", SqlValue::Text(group_id.clone())),
                    ("announcement_", SqlValue::Text(text.clone())),
                    ("announcement_editor_", SqlValue::Text(attempt.own.clone())),
                    ("announcement_publish_time_", SqlValue::Integer(edited)),
                    ("xml_announcement_", SqlValue::Text(xml)),
                ];
                wechat_profile::apply_group_patch(
                    location,
                    keys,
                    &GroupProjection {
                        username: group_id.clone(),
                        fields: RawFields::new(),
                        detail_fields: Some(
                            detail.into_iter().map(|(k, v)| (k.into(), v)).collect(),
                        ),
                        members: vec![],
                        complete_roster: false,
                    },
                    options,
                )?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Record-based actions write their whole accepted change to the profile, so
/// their operations report a complete projection with no gaps.
pub(super) fn projects_completely(action: &GroupMutation) -> bool {
    matches!(
        action,
        GroupMutation::Pin { .. }
            | GroupMutation::Fold { .. }
            | GroupMutation::Remark { .. }
            | GroupMutation::SaveToContacts { .. }
            | GroupMutation::SetAnnouncement { .. }
    )
}

/// Primary flags (field 8) of the `ModContact` an oplog opcode 2 request sent.
fn sent_mod_contact_flag(rpc: &GroupRpc) -> Result<u32> {
    Ok(u32::try_from(p::scalar(&sent_mod_contact(rpc)?, 8)?)?)
}

/// The fields of the `ModContact` an oplog opcode 2 request sent.
pub(super) fn sent_mod_contact(rpc: &GroupRpc) -> Result<Vec<p::Field>> {
    let outer = p::decode(&rpc.body)?;
    let list = p::decode(p::data(&outer, 1)?)?;
    let item = p::decode(p::data(&list, 2)?)?;
    ensure!(p::scalar(&item, 1)? == 2, codes::INVALID_GROUP_OPERATION);
    p::decode(&p::unbuffer(p::data(&item, 2)?)?)
}

fn patch_contact(
    location: &ProfileLocation,
    keys: &KeyFile,
    options: &WriteOptions,
    username: &str,
    values: &[(&str, u32)],
) -> Result<()> {
    wechat_profile::apply_contact_patch(
        location,
        keys,
        &ContactProjection {
            username: username.into(),
            fields: values
                .iter()
                .map(|(name, value)| ((*name).into(), SqlValue::Integer(value.to_string())))
                .collect(),
        },
        options,
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "group_snapshots_tests.rs"]
mod tests;
