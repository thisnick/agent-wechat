//! Live requests about one joined group, such as its invite QR code and its
//! pinned messages.
use super::*;
use wechat_protocol::ServiceRejected;

/// A joined group and the account writer lock, held by one blocking worker.
pub(super) struct LiveGroup {
    pub(super) core: Arc<Core>,
    pub(super) account: String,
    pub(super) group: String,
    permit: crate::account_network::AccountNetworkPermit,
    fence: SessionFence,
}

impl LiveGroup {
    /// Send one request and return its raw reply. The writer lock is released
    /// while the request is on the network, and renewed credentials are saved
    /// only if nothing replaced them meanwhile.
    pub(super) fn request(
        &mut self,
        call: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState, &str) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let Self {
            core,
            account,
            group,
            permit,
            fence,
        } = self;
        let mut state = core.session_state(account, fence)?;
        let expected = core
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = core.store.runtime(account, "desired")?;
        let raw = permit.transfer(core, account, || {
            call(core.account_upstream(account)?.as_ref(), &mut state, group)
        })?;
        core.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
        Ok(raw)
    }

    /// Send one change and `check` its reply. A refusal gets the code
    /// `rejected`, and one reported as not submitted keeps its own error. Any
    /// other failure is returned as `Ok`: the change may have been made, and
    /// only reading the group again shows it.
    pub(super) fn send_once(
        &mut self,
        rejected: wechat_error::ErrorCode,
        call: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState, &str) -> Result<Vec<u8>>,
        check: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<Option<anyhow::Error>> {
        match self.request(call).and_then(|raw| check(&raw)) {
            Ok(()) => Ok(None),
            Err(error)
                if error.is::<wechat_protocol::NativeRequestNotSubmitted>()
                    || authentication_required(&error) =>
            {
                Err(error)
            }
            Err(error) if ServiceRejected::find(&error).is_some() => Err(error.context(rejected)),
            Err(error) => Ok(Some(error)),
        }
    }
}

impl Core {
    /// Run `action` on a group this account has joined, under the account
    /// guard and session fence like other interactive reads.
    pub(super) async fn live_group<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        group: &str,
        source: &str,
        action: impl FnOnce(&mut LiveGroup) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        ensure!(group.ends_with("@chatroom"), codes::INVALID_GROUP_IDENTITY);
        self.session_request(account, source, |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let (account, group) = (account.to_owned(), group.to_owned());
            blocking(move || {
                core.ensure_joined_group(&account, &group)?;
                action(&mut LiveGroup {
                    core,
                    account,
                    group,
                    permit: crate::account_network::AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    },
                    fence,
                })
            })
            .await
        })
        .await
    }

    fn ensure_joined_group(&self, account: &str, group: &str) -> Result<()> {
        let contact = self.group_contact(account, group)?;
        ensure!(
            contact.is_group
                && matches!(contact.local_type, Some(1..=3))
                && contact_not_deleted(&contact.raw_fields)
                && integer(&contact.raw_fields, "is_in_chat_room") == Some(1),
            codes::ORDINARY_GROUP_REQUIRED
        );
        Ok(())
    }
}
