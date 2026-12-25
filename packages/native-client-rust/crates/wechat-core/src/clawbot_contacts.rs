//! The contact records of WeChat ClawBot chats, which hold their name, pin
//! and mute. They are read again when the push session starts, when a notice
//! says one changed, and once a chat without a record gets a message.
use super::*;
use wechat_protocol::byp_contact;
use wechat_protocol::ContactLookup;

impl Core {
    /// Read the records of the saved ClawBot chats and save them as contacts:
    /// all of them, or with `missing` only those that have none.
    pub(super) async fn refresh_clawbot_contacts(
        self: &Arc<Self>,
        account: &str,
        fence: &SessionFence,
        missing: bool,
    ) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            return Ok(());
        }
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let fence = fence.clone();
        blocking(move || {
            let chats = core.clawbot_chats(&account, missing)?;
            if chats.is_empty() {
                return Ok(());
            }
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let mut state = core.push_state(&account, &fence)?;
            let expected = core
                .store
                .runtime(&account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let request = byp_contact::contacts_request(&state, &chats)?;
            let upstream = core.account_upstream(&account)?;
            let raw = permit.transfer(&core, &account, || {
                upstream.contact_rpc_raw(&mut state, &request)
            })?;
            core.save_push_state(&account, &state, &expected, &fence)?;
            let contacts = byp_contact::contacts_response(&raw)?;
            let lookup = ContactLookup {
                contacts,
                results: Vec::new(),
            };
            core.save_live_contacts(&account, chats, raw, lookup)
        })
        .await
    }

    /// The saved ClawBot chats, newest first, as many as one request takes.
    /// Saving a message leaves a contact without flags, so a chat is `missing`
    /// its record while its mute is unknown.
    fn clawbot_chats(&self, account: &str, missing: bool) -> Result<Vec<String>> {
        let reader = self.profile_reader_owned(account)?;
        let query = wechat_profile::ListQuery {
            search: Some("@weclaw".into()),
            limit: Some(byp_contact::CONTACT_LIMIT),
            ..Default::default()
        };
        let mut chats: Vec<String> = reader
            .threads(&query)?
            .items
            .into_iter()
            .map(|chat| chat.username)
            .filter(|id| wechat_protocol::byp_sync::is_clawbot_chat(id))
            .collect();
        if missing {
            let muted = reader.thread_muted(&chats)?;
            chats.retain(|id| muted.get(id).copied().flatten().is_none());
        }
        Ok(chats)
    }
}
