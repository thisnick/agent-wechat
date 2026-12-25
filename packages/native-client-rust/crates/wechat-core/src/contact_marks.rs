//! Starring and blocking a contact, as Linux 4.1.13.26 does, and routing the
//! other `contact.flag` settings. An ordinary contact's star or block is one
//! full-contact write (CGI 681, opcode 2) built from WeChat's current copy; a
//! WeCom contact's is CGI 806 (type 6 or 2), finished by sync. Groups can't
//! be starred or blocked. Linux writes an ordinary contact's new flag before
//! WeChat replies and keeps the request in `contact.db`'s `oplog` table; this
//! writes it once WeChat accepts and keeps the pending work in the sidecar,
//! as ordinary pin and mute do.
use super::wecom_edits::ContactFlag;
use super::*;
use wechat_protocol::ContactMark;

impl Core {
    /// The request for one flag setting: a WeCom chat's pin, mute or fold or a
    /// ClawBot chat's pin or mute from the thread routes, or a contact's star
    /// or block.
    pub(super) fn flag_rpc(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
        expected_version: Option<&str>,
    ) -> Result<Option<ContactRpc>> {
        if wechat_protocol::byp_sync::is_clawbot_chat(username) {
            return self.clawbot_flag_rpc(account, username, flag, on);
        }
        match flag {
            ContactFlag::Pin | ContactFlag::Mute => {
                self.wecom_flag_rpc(account, username, flag, on)
            }
            ContactFlag::Fold => self.wecom_fold_rpc(account, username, on),
            ContactFlag::Star | ContactFlag::Block => {
                let version = expected_version.context(codes::INVALID_CONTACT_INPUT)?;
                if is_wecom(username) {
                    self.wecom_mark_rpc(account, username, flag, on, version)
                } else {
                    self.ordinary_mark_rpc(account, username, flag, on, version)
                }
            }
        }
    }

    /// An ordinary contact's star or block. The write copies field 8 whole,
    /// privacy bits included, so like a remark it waits for any privacy
    /// change on the contact and is refused for contacts a remark is refused
    /// for. A setting WeChat already has sends nothing, even against an
    /// older version, so a repeat succeeds.
    fn ordinary_mark_rpc(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
        expected_version: &str,
    ) -> Result<Option<ContactRpc>> {
        ensure!(
            !username.ends_with("@chatroom") && !username.ends_with("@im.chatroom"),
            codes::ORDINARY_CONTACT_REQUIRED
        );
        let before = self.current_contact_privacy(account, username, None)?;
        self.ensure_no_active_contact_privacy(account, username, None)?;
        let mark = if flag == ContactFlag::Star {
            ContactMark::Star
        } else {
            ContactMark::Block
        };
        let record = self.current_wechat_record(account, username)?;
        let rpc = wechat_protocol::contact_mark_request(&record, mark, on)?;
        if rpc.is_some() {
            ensure!(
                before.version == expected_version,
                codes::STALE_CONTACT_PRIVACY
            );
        }
        Ok(rpc)
    }

    /// Check an ordinary star or block again just before it is sent.
    pub(super) fn recheck_ordinary_mark(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
    ) -> Result<()> {
        if let ContactMutation::SetContactFlag {
            username,
            expected_version: Some(version),
            ..
        } = &attempt.action
        {
            if attempt.rpc.is_some() && !is_wecom(username) {
                self.current_contact_privacy(account, username, Some(version))?;
                self.ensure_no_active_contact_privacy(account, username, Some(id))?;
            }
        }
        Ok(())
    }

    /// Save an ordinary star or block WeChat now holds in the contact's flag:
    /// after it accepted the write, or when its copy already had it.
    pub(super) fn project_ordinary_mark(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
        intent: &str,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        wechat_profile::apply_contact_flag_patch(
            &location,
            &keys,
            username,
            flag.bit(),
            on,
            &self.write_options(account, intent)?,
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "contact_marks_tests.rs"]
mod tests;
