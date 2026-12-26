//! Pinning and muting a WeChat ClawBot chat (CGI 12607, `bypoplog`). The
//! contact record keeps both, as for a friend; this saves them once WeChat
//! accepts the change. No other contact setting is offered for these chats.
use super::*;
use wechat_protocol::byp_contact::{self, ChatSetting};

impl Core {
    /// The request that pins or mutes a ClawBot chat, or `None` when the saved
    /// record already shows the setting.
    pub(super) fn clawbot_flag_rpc(
        &self,
        account: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
    ) -> Result<Option<ContactRpc>> {
        let setting = match flag {
            ContactFlag::Pin => ChatSetting::Pin,
            ContactFlag::Mute => ChatSetting::Mute,
            _ => bail!(codes::ORDINARY_THREAD_REQUIRED),
        };
        let reader = self.profile_reader_owned(account)?;
        let contact = reader.contact(username)?;
        ensure!(
            reader.thread_exists(username)?,
            codes::THREAD_SESSION_UNAVAILABLE
        );
        self.authorized_contact_admission(account)?;
        if (wecom_edits::saved_flag(&contact)? & flag.bit() != 0) == on {
            return Ok(None);
        }
        let request =
            byp_contact::setting_request(&self.account_state(account)?, username, setting, on)?;
        Ok(Some(request))
    }

    /// Save a pin or mute WeChat now holds. `time` is when it accepted the
    /// change, which a chat newly pinned or unpinned is sorted by.
    pub(super) fn project_clawbot_flag(
        &self,
        account: &str,
        id: &str,
        username: &str,
        flag: ContactFlag,
        on: bool,
        time: i64,
    ) -> Result<()> {
        if flag != ContactFlag::Pin {
            return self.project_ordinary_mark(account, username, flag, on, id);
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, id)?;
        let time = u32::try_from(time)?;
        wechat_profile::apply_contact_pin_patch(
            &location, &keys, username, on, false, time, &options,
        )?
        .context(codes::CONTACT_STATE_INCOMPLETE)?;
        let event = crate::ThreadUpdatedEvent {
            operation_id: Some(id.to_owned()),
            origin: Some("native_mutation".into()),
            pinned: Some(on),
            ..crate::ThreadUpdatedEvent::of(username)
        };
        self.store
            .append_event_once(account, &format!("clawbot-pin:{id}"), &event)?;
        Ok(())
    }
}
