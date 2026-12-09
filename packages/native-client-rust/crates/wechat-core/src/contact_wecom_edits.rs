//! Editing and removing WeCom (`@openim`) contacts with CGI 806, as Linux
//! 4.1.13.26 does: one request per change, nothing written locally, and the
//! operation finishes when sync shows the change (command 400 for a remark,
//! pin, mute or fold; command 402 for a removal). Folding a pinned chat also
//! unpins it with a second request (`contact_wecom_fold.rs`). Labels aren't
//! offered for WeCom contacts: Linux has no way to set them and stores none.
use super::*;
use wechat_protocol::openim::{self, OpenImContactRecord, OpenImOplog};

/// A contact setting kept as one `contact.flag` bit. A WeCom contact's is
/// changed with CGI 806; an ordinary contact's star or block with CGI 681.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactFlag {
    /// Pin the chat (type 1); `contact.flag` bit `0x800` after sync.
    Pin,
    /// Mute the chat (type 5); `contact.flag` bit `0x200` after sync.
    Mute,
    /// Star the contact (type 6); bit `0x40`.
    Star,
    /// Block the contact (type 2); bit `0x08`.
    Block,
    /// Fold the chat into "Minimized Groups" (type 17). A WeCom chat shows it
    /// as bit `0x80` of the extension flag (`OpenIMContactExtData` field 7),
    /// not in `contact.flag`.
    Fold,
}

impl ContactFlag {
    /// The bit that shows the setting after sync: in `contact.flag`, or for
    /// a fold in the extension flag.
    pub(in crate::runtime) fn bit(self) -> u32 {
        match self {
            Self::Pin => 0x800,
            Self::Mute => 0x200,
            Self::Star => 0x40,
            Self::Block => 0x08,
            Self::Fold => 0x80,
        }
    }

    /// Whether a WeCom row with these flags shows the setting on.
    fn shown(self, flag: u32, ext_flag: u32) -> bool {
        let word = if self == Self::Fold { ext_flag } else { flag };
        word & self.bit() != 0
    }

    fn change(self, username: &str, on: bool) -> OpenImOplog {
        let username = username.to_owned();
        match self {
            Self::Pin => OpenImOplog::SetTop { username, on },
            Self::Mute => OpenImOplog::SetMute { username, on },
            Self::Star => OpenImOplog::SetStar { username, on },
            Self::Block => OpenImOplog::SetBlackList { username, on },
            Self::Fold => OpenImOplog::SetMsgFold { username, on },
        }
    }
}

/// The contact request for pinning, muting or folding a WeCom (`@openim`)
/// chat from the thread routes, or `None` for every other group route action.
pub(in crate::runtime) fn wecom_chat_setting(
    action: &wechat_protocol::GroupMutation,
) -> Option<ContactMutation> {
    use wechat_protocol::GroupMutation;
    let (username, flag, on) = match action {
        GroupMutation::Pin { thread_id, pinned } => (thread_id, ContactFlag::Pin, *pinned),
        GroupMutation::Mute { thread_id, muted } => (thread_id, ContactFlag::Mute, *muted),
        GroupMutation::Fold { thread_id, folded } => (thread_id, ContactFlag::Fold, *folded),
        _ => return None,
    };
    is_wecom(username).then(|| ContactMutation::SetContactFlag {
        username: username.clone(),
        flag,
        on,
        expected_version: None,
    })
}

/// The WeCom contact a remark, pin, mute or fold changes, or `None` for any
/// other operation.
pub(super) fn wecom_edit_target(action: &ContactMutation) -> Option<&str> {
    edited_setting(action).map(|(username, _)| username)
}

pub(super) fn saved_flag(contact: &wechat_profile::Contact) -> Result<u32> {
    match contact.raw_fields.get("flag") {
        Some(wechat_profile::SqlValue::Integer(value)) => Ok(value
            .parse::<u32>()
            .context(codes::CONTACT_FLAGS_UNRESOLVED)?),
        _ => bail!(codes::CONTACT_FLAGS_UNRESOLVED),
    }
}

impl Core {
    /// A saved WeCom friend's row; anyone else is not a contact to edit.
    fn wecom_friend(&self, account: &str, username: &str) -> Result<wechat_profile::Contact> {
        let contact = self.profile_reader_owned(account)?.contact(username)?;
        ensure!(
            contact.local_type == Some(5) && saved_flag(&contact)? & 1 != 0,
            codes::CONTACT_NOT_FOUND
        );
        Ok(contact)
    }

    /// A saved WeCom friend's row, checked against the version returned with
    /// the contact. Admission and the recheck before sending both use it.
    pub(super) fn current_wecom_contact(
        &self,
        account: &str,
        username: &str,
        expected_version: &str,
    ) -> Result<wechat_profile::Contact> {
        let contact = self.wecom_friend(account, username)?;
        let snapshot = canonical_privacy(account, username, &contact)?;
        ensure!(
            snapshot.version == expected_version,
            codes::STALE_CONTACT_PRIVACY
        );
        Ok(contact)
    }

    /// Remove a WeCom contact (type 4). Chat history stays, as for ordinary
    /// contacts; the row goes when command 402 arrives. Someone already
    /// removed, or never saved, is left as they are: a repeated removal
    /// succeeds without sending anything.
    pub(super) fn wecom_remove_rpc(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Option<ContactRpc>> {
        let contact = match self.profile_reader_owned(account)?.contact(username) {
            Ok(contact) => contact,
            Err(wechat_profile::ProfileError::NotCached) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            matches!(contact.local_type, Some(5 | 6)),
            codes::CONTACT_NOT_FOUND
        );
        if contact.local_type != Some(5) || saved_flag(&contact)? & 1 == 0 {
            return Ok(None);
        }
        Ok(Some(openim::oplog_request(&OpenImOplog::DelContact {
            username: username.to_owned(),
        })?))
    }

    /// Set or clear a WeCom contact's remark (type 3) against the version
    /// returned with the contact. Nothing is sent when the saved remark
    /// already matches and no earlier remark edit is still waiting for sync.
    pub(super) fn wecom_remark_rpc(
        &self,
        account: &str,
        username: &str,
        remark: Option<&str>,
        expected_version: &str,
    ) -> Result<Option<ContactRpc>> {
        let contact = self.current_wecom_contact(account, username, expected_version)?;
        self.ensure_no_active_contact_privacy(account, username, None)?;
        self.authorized_contact_admission(account)?;
        let desired = remark.unwrap_or("");
        if contact.remark.as_deref().unwrap_or("") == desired
            && !self.wecom_edit_awaiting(account, username, Setting::Remark)?
        {
            return Ok(None);
        }
        Ok(Some(openim::oplog_request(&OpenImOplog::SetRemark {
            username: username.to_owned(),
            remark: desired.to_owned(),
        })?))
    }

    /// Pin or mute a WeCom contact's chat (types 1 and 5). Linux offers both
    /// from the chat list for any WeCom chat; pinning needs the chat to exist.
    /// Nothing is sent when the setting already matches and no earlier edit
    /// of it is still waiting for sync.
    pub(super) fn wecom_flag_rpc(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
    ) -> Result<Option<ContactRpc>> {
        let reader = self.profile_reader_owned(account)?;
        let contact = reader.contact(username)?;
        ensure!(
            matches!(contact.local_type, Some(5 | 6)),
            codes::CONTACT_NOT_FOUND
        );
        if flag == ContactFlag::Pin {
            ensure!(
                reader.thread_exists(username)?,
                codes::THREAD_SESSION_UNAVAILABLE
            );
        }
        self.authorized_contact_admission(account)?;
        if (saved_flag(&contact)? & flag.bit() != 0) == on
            && !self.wecom_edit_awaiting(account, username, Setting::Flag(flag))?
        {
            return Ok(None);
        }
        Ok(Some(openim::oplog_request(&flag.change(username, on))?))
    }

    /// Fold or unfold a WeCom chat (type 17), as Linux offers from the chat
    /// list. Folding needs the chat to be muted. Nothing is sent when the
    /// saved row already shows the setting, no earlier fold of it is still
    /// waiting for sync, and a fold has no pin to undo.
    pub(super) fn wecom_fold_rpc(
        &self,
        account: &str,
        username: &str,
        on: bool,
    ) -> Result<Option<ContactRpc>> {
        let reader = self.profile_reader_owned(account)?;
        let contact = reader.contact(username)?;
        ensure!(
            matches!(contact.local_type, Some(5 | 6)),
            codes::CONTACT_NOT_FOUND
        );
        let flag = saved_flag(&contact)?;
        // A mute WeChat accepted counts before sync brings it back.
        ensure!(
            !on || self.wecom_setting(account, username, flag, ContactFlag::Mute)?,
            codes::FOLD_REQUIRES_MUTE
        );
        self.authorized_contact_admission(account)?;
        let folded = reader.thread_folded(&[username.to_owned()])?;
        let folded = folded.get(username).copied().flatten();
        let unpin = on && self.wecom_setting(account, username, flag, ContactFlag::Pin)?;
        if folded == Some(on)
            && !unpin
            && !self.wecom_edit_awaiting(account, username, Setting::Flag(ContactFlag::Fold))?
        {
            return Ok(None);
        }
        Ok(Some(openim::oplog_request(
            &ContactFlag::Fold.change(username, on),
        )?))
    }

    /// The unpin (type 1, off) that follows folding a pinned WeCom chat, as
    /// Linux sends it right after the fold. `None` for any other operation,
    /// and when the fold sends nothing.
    pub(super) fn wecom_fold_unpin(
        &self,
        account: &str,
        action: &ContactMutation,
        rpc: Option<&ContactRpc>,
    ) -> Result<Option<ContactRpc>> {
        let ContactMutation::SetContactFlag {
            username,
            flag: ContactFlag::Fold,
            on: true,
            ..
        } = action
        else {
            return Ok(None);
        };
        if rpc.is_none() || !is_wecom(username) {
            return Ok(None);
        }
        let contact = self.profile_reader_owned(account)?.contact(username)?;
        if !self.wecom_setting(account, username, saved_flag(&contact)?, ContactFlag::Pin)? {
            return Ok(None);
        }
        Ok(Some(openim::oplog_request(
            &ContactFlag::Pin.change(username, false),
        )?))
    }

    /// Whether WeChat has the WeCom chat pinned: what the newest pin edit
    /// still waiting for sync set, or else the saved flag (`flag`).
    /// A WeCom chat's pin or mute as it will be once sync catches up: the
    /// newest edit of it still waiting for sync, otherwise the saved bit.
    fn wecom_setting(
        &self,
        account: &str,
        username: &str,
        flag: u32,
        setting: ContactFlag,
    ) -> Result<bool> {
        let awaiting = self
            .awaiting_wecom_edits(account, username)?
            .into_iter()
            .filter_map(|(stored, attempt)| match attempt.action {
                ContactMutation::SetContactFlag { flag, on, .. } if flag == setting => {
                    Some((stored.operation.created_at, on))
                }
                _ => None,
            })
            .max_by(|left, right| left.0.cmp(&right.0));
        Ok(match awaiting {
            Some((_, on)) => on,
            None => flag & setting.bit() != 0,
        })
    }

    /// Star or block a saved WeCom contact (type 6 or 2) against the version
    /// returned with the contact. A setting already in place, with no earlier
    /// edit of it still waiting for sync, sends nothing, so a repeat succeeds.
    pub(super) fn wecom_mark_rpc(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
        expected_version: &str,
    ) -> Result<Option<ContactRpc>> {
        let contact = self.wecom_friend(account, username)?;
        if (saved_flag(&contact)? & flag.bit() != 0) == on
            && !self.wecom_edit_awaiting(account, username, Setting::Flag(flag))?
        {
            return Ok(None);
        }
        let snapshot = canonical_privacy(account, username, &contact)?;
        ensure!(
            snapshot.version == expected_version,
            codes::STALE_CONTACT_PRIVACY
        );
        self.authorized_contact_admission(account)?;
        Ok(Some(openim::oplog_request(&flag.change(username, on))?))
    }

    /// Finish WeCom remark, pin, mute and fold operations that a synced
    /// record (command 400 or an 881 reply) now shows.
    pub(in crate::runtime) fn settle_wecom_contact_edits(
        &self,
        account: &str,
        record: &OpenImContactRecord,
    ) -> Result<()> {
        let shown = (record.flag, record.ext_flag);
        self.settle_shown_wecom_edits(account, &record.username, &record.remark, shown)
    }

    /// Finish WeCom edits for `username` that the saved row already shows:
    /// sync can save the change before the operation is published as waiting
    /// for it.
    pub(super) fn settle_saved_wecom_edits(&self, account: &str, username: &str) -> Result<()> {
        let reader = self.profile_reader_owned(account)?;
        let Ok(contact) = reader.contact(username) else {
            return Ok(());
        };
        let remark = contact.remark.clone().unwrap_or_default();
        let folded = reader.thread_folded(&[username.to_owned()])?;
        let ext_flag = match folded.get(username).copied().flatten() {
            Some(true) => ContactFlag::Fold.bit(),
            _ => 0,
        };
        let shown = (saved_flag(&contact)?, ext_flag);
        self.settle_shown_wecom_edits(account, username, &remark, shown)
    }

    /// Mark earlier edits of the same setting that still wait for sync as
    /// superseded by operation `id`, which WeChat has just accepted: sync
    /// shows only the latest value, so they would otherwise wait forever.
    pub(super) fn supersede_wecom_edits(
        &self,
        account: &str,
        id: &str,
        action: &ContactMutation,
    ) -> Result<()> {
        let Some((username, setting)) = edited_setting(action) else {
            return Ok(());
        };
        self.supersede_wecom_setting(account, id, username, setting)
    }

    /// Mark earlier pin edits of `username` still waiting for sync as
    /// superseded by operation `id`, whose unpin WeChat has just accepted.
    pub(super) fn supersede_wecom_pin_edits(
        &self,
        account: &str,
        id: &str,
        username: &str,
    ) -> Result<()> {
        let setting = Setting::Flag(ContactFlag::Pin);
        self.supersede_wecom_setting(account, id, username, setting)
    }

    fn supersede_wecom_setting(
        &self,
        account: &str,
        id: &str,
        username: &str,
        setting: Setting,
    ) -> Result<()> {
        for (stored, attempt) in self.awaiting_wecom_edits(account, username)? {
            if stored.operation.id != id
                && edited_setting(&attempt.action).map(|(_, s)| s) == Some(setting)
            {
                self.finish_wecom_edit(stored, Projection::Superseded)?;
            }
        }
        Ok(())
    }

    fn settle_shown_wecom_edits(
        &self,
        account: &str,
        username: &str,
        shown_remark: &str,
        (shown_flag, shown_ext_flag): (u32, u32),
    ) -> Result<()> {
        for (stored, attempt) in self.awaiting_wecom_edits(account, username)? {
            let shown = match &attempt.action {
                ContactMutation::UpdateRemark { remark, .. } => {
                    shown_remark == remark.as_deref().unwrap_or("")
                }
                ContactMutation::SetContactFlag { flag, on, .. } => {
                    flag.shown(shown_flag, shown_ext_flag) == *on
                }
                _ => false,
            };
            if shown {
                self.finish_wecom_edit(stored, Projection::Complete)?;
            }
        }
        Ok(())
    }

    fn wecom_edit_awaiting(&self, account: &str, username: &str, setting: Setting) -> Result<bool> {
        Ok(self
            .awaiting_wecom_edits(account, username)?
            .iter()
            .any(|(_, attempt)| edited_setting(&attempt.action).map(|(_, s)| s) == Some(setting)))
    }

    /// Accepted WeCom edits of `username` still waiting for sync. Other
    /// waiting operations are skipped before their sealed attempt is opened.
    fn awaiting_wecom_edits(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Vec<(wechat_store::StoredContactMutation, Attempt)>> {
        let mut edits = Vec::new();
        for stored in self.store.pending_contact_relationships(account)? {
            let result = &stored.operation.result;
            let projection = Projection::deserialize(&result["profileProjection"]).ok();
            if result["peerId"] != username || projection != Some(Projection::AwaitingContactSync) {
                continue;
            }
            let (attempt, _) = self.load_contact_attempt(&stored)?;
            if wecom_edit_target(&attempt.action) == Some(username) {
                edits.push((stored, attempt));
            }
        }
        Ok(edits)
    }

    fn finish_wecom_edit(
        &self,
        stored: wechat_store::StoredContactMutation,
        projection: Projection,
    ) -> Result<()> {
        let step = stored.step;
        let phase = stored.phase.clone();
        let mut op = stored.operation;
        op.result["profileProjection"] = json!(projection);
        op.updated_at = now();
        self.store.advance_contact_mutation(&op, &phase, step)
    }
}

/// Where an accepted WeCom edit stands against contact sync, as the
/// operation's `profileProjection`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Projection {
    /// Waiting for sync to show the change.
    AwaitingContactSync,
    /// Sync shows the change.
    Complete,
    /// A later edit of the same setting replaced it before sync showed it.
    Superseded,
}

/// The setting a WeCom edit changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    Remark,
    Flag(ContactFlag),
}

/// The contact and setting a WeCom remark, pin, mute or fold changes.
fn edited_setting(action: &ContactMutation) -> Option<(&str, Setting)> {
    match action {
        ContactMutation::UpdateRemark { username, .. } if is_wecom(username) => {
            Some((username, Setting::Remark))
        }
        ContactMutation::SetContactFlag { username, flag, .. } if is_wecom(username) => {
            Some((username, Setting::Flag(*flag)))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "contact_wecom_edits_tests.rs"]
mod tests;
