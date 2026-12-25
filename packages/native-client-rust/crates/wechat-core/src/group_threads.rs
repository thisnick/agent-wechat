//! Chat settings that share the group mutation journal: mute, pin and fold
//! for an ordinary direct chat or a joined group. WeCom chats take the
//! contact route instead (`contact_wecom_edits.rs`).
//!
//! Folding ("Minimized Groups", Linux's Minimize) follows Linux 4.1.13.26's
//! `CoModifyContactMsgBoxStatus`: it is offered only for a muted chat, and
//! folding a pinned chat unpins it. A group's fold is oplog opcode 74, and a
//! group Linux has saved as pinned also gets a full-contact write; a direct
//! chat's is one full-contact write (`wechat_protocol::contact_folding_requests`).
//! Linux saves the new flags before WeChat replies; this saves each step
//! once WeChat accepts it. Only an accepted full-contact write unpins a chat
//! and moves its session's sort time, and a group's unfold uses the same
//! writer as pinning a folded group (`NativeGroupEdit::Unfold`).
use super::*;
use wechat_profile::{ContactFoldWrite, KeyFile, ProfileLocation, WriteOptions};

/// `contact.flag` bit of a pinned chat.
const PINNED: i64 = 0x800;
/// `contact.flag` bit of a folded group.
const GROUP_FOLDED: i64 = 0x1000_0000;
/// Secondary flag bit (ModContact field 83) of a folded direct chat.
const DIRECT_FOLDED: u32 = 0x80;

impl Core {
    /// Check the chat or group an action targets before admitting it. Returns
    /// whether a group is folded ("minimized"), which unmuting it also undoes.
    pub(crate) fn check_group_target(&self, account: &str, action: &GroupMutation) -> Result<bool> {
        let Some(target) = action.target() else {
            return Ok(false);
        };
        let contact = self.group_contact(account, target)?;
        let thread_setting = matches!(
            action,
            GroupMutation::Mute { .. } | GroupMutation::Pin { .. } | GroupMutation::Fold { .. }
        );
        let mut minimized = false;
        if thread_setting && !target.ends_with("@chatroom") {
            let is_official_account = !target.contains('@')
                && matches!(contact.local_type, None | Some(0..=4))
                && integer(&contact.raw_fields, "verify_flag")
                    .and_then(|v| u32::try_from(v).ok())
                    .is_some_and(|v| v & 8 != 0);
            let allowed_for_action = match action {
                GroupMutation::Fold { .. } => contact.local_type == Some(1) && !is_official_account,
                GroupMutation::Pin { .. } | GroupMutation::Mute { .. } => {
                    contact.local_type == Some(1) || is_official_account
                }
                _ => false,
            };
            ensure!(
                !contact.is_group
                    && allowed_for_action
                    && contact_not_deleted(&contact.raw_fields)
                    && integer(&contact.raw_fields, "flag")
                        .is_some_and(|flag| u32::try_from(flag).is_ok() && flag & 1 != 0),
                codes::ORDINARY_CONTACT_REQUIRED
            );
        } else {
            ensure!(
                contact.is_group
                    // 1 once saved to Contacts, 3 after the official
                    // client removes it from Contacts; see joined_group.
                    && matches!(contact.local_type, Some(1..=3))
                    && contact_not_deleted(&contact.raw_fields)
                    && integer(&contact.raw_fields, "is_in_chat_room") == Some(1),
                codes::ORDINARY_GROUP_REQUIRED
            );
            let flag =
                integer(&contact.raw_fields, "flag").context(codes::GROUP_STATE_INCOMPLETE)?;
            minimized = flag & GROUP_FOLDED != 0;
        }
        match action {
            GroupMutation::Pin { .. } => {
                let reader = self.profile_reader_owned(account)?;
                ensure!(
                    reader
                        .thread_pinned(&[target.to_owned()])?
                        .get(target)
                        .copied()
                        .flatten()
                        .is_some(),
                    codes::ORDINARY_THREAD_REQUIRED
                );
                ensure!(
                    reader.thread_exists(target)?,
                    codes::THREAD_SESSION_UNAVAILABLE
                );
            }
            // The official client offers folding only for a muted chat.
            // Unfolding is always allowed.
            GroupMutation::Fold { folded: true, .. } => {
                let reader = self.profile_reader_owned(account)?;
                let muted = reader.thread_muted(&[target.to_owned()])?;
                ensure!(
                    muted.get(target).copied().flatten() == Some(true),
                    codes::FOLD_REQUIRES_MUTE
                );
            }
            _ => {}
        }
        Ok(minimized)
    }

    /// The fold requests that need WeChat's current copy of the chat: a
    /// direct chat's always, and a group's when folding one the profile has
    /// as pinned, which Linux also unpins. `None` for a group's opcode 74
    /// alone, which needs no copy.
    pub(super) fn fold_snapshot_requests(
        &self,
        account: &str,
        thread_id: &str,
        folded: bool,
    ) -> Result<Option<Vec<GroupRpc>>> {
        if thread_id.ends_with("@chatroom") {
            let contact = self.group_contact(account, thread_id)?;
            let flag =
                integer(&contact.raw_fields, "flag").context(codes::GROUP_STATE_INCOMPLETE)?;
            if !folded || flag & PINNED == 0 {
                return Ok(None);
            }
        }
        let record = self.current_contact_record(account, thread_id)?;
        let requests = wechat_protocol::contact_folding_requests(&record, folded)
            .context(codes::THREAD_FOLDING_UNAVAILABLE)?;
        Ok(Some(requests))
    }

    /// Save an accepted direct chat mute bit. An unmute that cleared the
    /// fold bit it sent (see `wechat_protocol::contact_notification_request`)
    /// also clears the saved fold.
    pub(super) fn project_direct_mute(
        &self,
        account: &str,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        thread_id: &str,
        muted: bool,
        rpc: &GroupRpc,
    ) -> Result<()> {
        ensure!(
            wechat_profile::apply_contact_mute_patch(location, keys, thread_id, muted, options)?
                .is_some(),
            codes::CONTACT_STATE_INCOMPLETE
        );
        let sent = snapshots::sent_mod_contact(rpc).context(codes::INVALID_GROUP_OPERATION)?;
        let unfolded = !muted
            && p::optional(&sent, 83)?.is_some()
            && p::scalar(&sent, 83)? & u64::from(DIRECT_FOLDED) == 0;
        if unfolded {
            let saved = self
                .profile_reader_owned(account)?
                .thread_folded(&[thread_id.to_owned()])?;
            if saved.get(thread_id).copied().flatten() == Some(true) {
                let time = u32::try_from(wechat_store::unix_seconds())?;
                let write = ContactFoldWrite::UnfoldDirect;
                wechat_profile::apply_contact_fold_patch(
                    location, keys, thread_id, write, time, options,
                )?;
            }
        }
        self.store.clear_runtime(
            account,
            &format!("contact-notifications-unresolved:{thread_id}"),
        )?;
        Ok(())
    }

    /// Save one accepted fold step. Opcode 74 sets a group's fold bit, or
    /// unfolds it with the writer pinning a folded group uses. A full-contact
    /// write saves the flags it sent, and moves the session's sort time when
    /// it unpins a pinned chat.
    pub(super) fn project_fold_step(
        &self,
        (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
        attempt: &Attempt,
        receipts: &Receipts,
        rpc: &GroupRpc,
    ) -> Result<()> {
        let GroupMutation::Fold { thread_id, folded } = &attempt.action else {
            bail!(codes::INVALID_GROUP_OPERATION);
        };
        let write = match rpc.opcode {
            Some(74) if *folded => ContactFoldWrite::FoldGroup,
            Some(74) => {
                let own = attempt.own.clone();
                let edit = NativeGroupEdit::Unfold { own };
                wechat_profile::apply_native_group_edit(location, keys, thread_id, edit, options)?;
                return Ok(());
            }
            Some(2) => {
                let sent =
                    snapshots::sent_mod_contact(rpc).context(codes::INVALID_GROUP_OPERATION)?;
                let flag = u32::try_from(p::scalar(&sent, 8)?)?;
                // A group's write sends its secondary flags unchanged, and
                // Linux leaves them as they are.
                let secondary = if thread_id.ends_with("@chatroom") {
                    None
                } else {
                    Some(u32::try_from(p::scalar(&sent, 83)?)?)
                };
                ContactFoldWrite::Contact { flag, secondary }
            }
            _ => bail!(codes::INVALID_GROUP_OPERATION),
        };
        let time = receipts
            .pin_projection_time
            .context(codes::PIN_PROJECTION_TIMESTAMP_MISSING)?;
        ensure!(
            wechat_profile::apply_contact_fold_patch(
                location, keys, thread_id, write, time, options
            )?
            .is_some(),
            codes::CONTACT_STATE_INCOMPLETE
        );
        Ok(())
    }
}

/// Record when a step that can unpin a chat was accepted, as the sort time
/// the projection gives the chat: a pin's full-contact write, or any fold
/// step. A fold keeps its first step's time.
pub(super) fn stamp_thread_receipt(
    action: &GroupMutation,
    rpc: &GroupRpc,
    receipts: &mut Receipts,
) -> Result<()> {
    let now = u32::try_from(wechat_store::unix_seconds())?;
    match action {
        GroupMutation::Pin { .. } if rpc.opcode == Some(2) => {
            receipts.pin_projection_time = Some(now);
        }
        GroupMutation::Fold { .. } => {
            receipts.pin_projection_time.get_or_insert(now);
        }
        _ => {}
    }
    Ok(())
}

/// Describe a chat setting in its operation's result: the chat it changed
/// and the value it sets. A direct chat has no group.
pub(super) fn thread_result(action: &GroupMutation, result: &mut Value) {
    if let GroupMutation::Mute { thread_id, .. }
    | GroupMutation::Pin { thread_id, .. }
    | GroupMutation::Fold { thread_id, .. } = action
    {
        result["threadId"] = json!(thread_id);
        if !thread_id.ends_with("@chatroom") {
            result["groupId"] = Value::Null;
        }
    }
    if snapshots::projects_completely(action) {
        result["projectionGaps"] = json!([]);
    }
    match action {
        GroupMutation::Pin { pinned, .. } => {
            result["pinned"] = json!(pinned);
            result["crossDatabaseAtomic"] = json!(false);
        }
        GroupMutation::Fold { folded, .. } => {
            result["folded"] = json!(folded);
            result["crossDatabaseAtomic"] = json!(false);
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "group_threads_tests.rs"]
mod tests;
