//! Sending a contact card through `POST /sends` (`kind: "contact_card"`). A
//! child of runtime so the send intent uses the actual `SendPayload` type.
use super::*;

impl Core {
    /// Send a native WeChat contact card (`contactId`) to a chat.
    pub async fn send_contact_card(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: crate::ContactCardSendRequest,
    ) -> Result<SendIntent> {
        request.validate()?;
        // Replay check before any upstream lookup or profile read so an already
        // queued/accepted send stays idempotent even if the contact or source
        // message later changes or is removed.
        if let Ok(prior) = self.store.send_by_key(account, key) {
            let sealed = self.store.send_payload(account, &prior.id)?;
            let old: SendPayload = serde_json::from_slice(&self.vault.open_record(
                account,
                "send-payload",
                &sealed,
            )?)?;
            if old.thread_id != request.destination()
                || !old.text.is_empty()
                || old.share.is_some()
                || old.quote.is_some()
                || old.mentions.is_some()
                || old.group_note.is_some()
                || old.contact_card.as_ref().map(|c| &c.request) != Some(&request)
            {
                bail!(codes::IDEMPOTENCY_CONFLICT);
            }
            return Ok(prior);
        }
        if self.media_job_by_key(account, key).is_ok() {
            bail!(codes::IDEMPOTENCY_CONFLICT);
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        let resolved = self.resolve_contact_card(account, &request).await?;
        let destination = request.destination().to_owned();
        self.queue_message_send(
            account,
            key,
            &destination,
            "",
            SendOptions {
                contact_card: Some(resolved),
                ..Default::default()
            },
        )
        .await
    }
    async fn resolve_contact_card(
        self: &Arc<Self>,
        account: &str,
        request: &crate::ContactCardSendRequest,
    ) -> Result<crate::contact_cards::ResolvedContactCardSend> {
        let crate::ContactCardSendRequest::ContactCard { contact_id, .. } = request;
        let state = self.account_state(account)?;
        let target_username = if contact_id == "self" {
            state.own_username.clone()
        } else {
            contact_id.clone()
        };
        anyhow::ensure!(
            !target_username.is_empty()
                && !target_username.ends_with("@openim")
                && !target_username.ends_with("@kefu.openim")
                && !target_username.ends_with("@stranger"),
            codes::UNSUPPORTED_CONTACT_CARD_TARGET
        );

        let profile = self
            .session_request(account, "contact_card_lookup", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                let target_username = target_username.clone();
                async move {
                    let guard = core.lock_account(&account).await?;
                    blocking(move || {
                        let mut permit = crate::account_network::AccountNetworkPermit {
                            guard: Some(guard),
                            runtime: tokio::runtime::Handle::current(),
                        };
                        let mut state = core.session_state(&account, &fence)?;
                        let expected = core
                            .store
                            .runtime(&account, "account-state")?
                            .context(codes::AUTH_REQUIRED)?;
                        let desired = core.store.runtime(&account, "desired")?;
                        let ids = vec![target_username.clone()];
                        let native = core.account_upstream(&account)?;
                        let raw = permit.transfer(&core, &account, || {
                            native.lookup_contacts_raw(&mut state, &ids)
                        })?;
                        core.save_network_state(
                            &account,
                            &state,
                            &expected,
                            &fence,
                            desired.as_deref(),
                        )?;
                        let lookup = wechat_protocol::wire::decode_contacts(&raw, &ids)?;
                        anyhow::ensure!(
                            lookup.results.iter().all(|code| *code == 0),
                            codes::CONTACT_NOT_FOUND
                        );
                        let record = lookup
                            .contacts
                            .into_iter()
                            .find(|c| c.username == target_username)
                            .context(codes::CONTACT_NOT_FOUND)?;
                        let mut profile =
                            wechat_protocol::contact_card::decode_contact_card_profile(
                                &record.raw,
                            )?;
                        if profile.nickname.is_empty() {
                            if let Ok(reader) = core.profile_reader_owned(&account) {
                                if let Ok(local) = reader.contact(&target_username) {
                                    if let Some(nick) = local
                                        .nickname
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        profile.nickname = nick.to_owned();
                                    }
                                }
                            }
                        }
                        Ok(profile)
                    })
                    .await
                }
            })
            .await?;

        let xml = wechat_protocol::contact_card::contact_card_xml(&profile)?;
        let summary = crate::contact_cards::session_summary_for_card(42, &xml);
        Ok(crate::contact_cards::ResolvedContactCardSend {
            request: request.clone(),
            msg_type: 42,
            xml,
            summary,
        })
    }
}
