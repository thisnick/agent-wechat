//! WeCom (`@openim`) people, as the official Linux 4.1.13.26 client handles
//! them:
//!
//! - finding one: CGI 881 with the group they are in, or with the ticket saved
//!   in their contact row, then saving the row the reply describes;
//! - the `recipientRef` of a received WeCom card (message type 66);
//! - the friend request: for a card, CGI 881 with the card's ticket first;
//!   then one CGI 667, and one CGI 243 with the greeting only when 667 answers
//!   that verification is required;
//! - accepting an incoming WeCom request with CGI 853.
//!
//! WeCom requests never use CGI 137, and the only privacy option they carry is
//! "Hide Their Moments".
use super::*;
use wechat_profile::{OpenImContactDetails, OpenImContactRow};
use wechat_protocol::openim::{self, OpenImAddOutcome, OpenImContactRecord};

/// The scene Linux opens a group member's card with. WeCom requests carry no
/// scene; only a card's (17) changes what is sent.
const GROUP_MEMBER_SCENE: u32 = 14;

/// A WeCom person's username: `<id>@openim`. Customer-service identities
/// (`@kefu.openim`) are not added this way.
pub(crate) fn is_wecom(username: &str) -> bool {
    username
        .strip_suffix("@openim")
        .is_some_and(|id| !id.is_empty() && !id.contains('@'))
}

/// The privacy flag a WeCom request carries. Linux offers only "Hide Their
/// Moments" for WeCom people, so the other two options are refused.
fn hide_their_posts(privacy: Option<&ContactPrivacySettings>) -> Result<bool> {
    let Some(privacy) = privacy else {
        return Ok(false);
    };
    ensure!(
        !privacy.chats_only && !privacy.hide_my_posts,
        codes::WECOM_PRIVACY_UNSUPPORTED
    );
    Ok(privacy.hide_their_posts)
}

/// One WeChat request of a WeCom friend request, in the order sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WecomStep {
    /// CGI 881 with the card's ticket, which saves the person's row.
    Lookup,
    /// CGI 667: add the person directly.
    Add,
    /// CGI 243: the verification request with the greeting.
    Verify,
}

/// The prepared requests of one WeCom friend request, sealed with the
/// mutation when it is admitted. The store's step counter says how many of
/// them were begun.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct WecomSend {
    /// Look the person up with the card's ticket before adding them, as Linux
    /// does when a WeCom card opens.
    pub(super) lookup: bool,
    /// The CGI 667 request.
    pub(super) add: ContactRpc,
    /// The CGI 243 request, sent only when 667 answers verification required.
    pub(super) verify: ContactRpc,
}

impl WecomSend {
    /// The request sent at `index`, counting from 0.
    pub(super) fn step(&self, index: usize) -> Option<WecomStep> {
        let steps: &[WecomStep] = if self.lookup {
            &[WecomStep::Lookup, WecomStep::Add, WecomStep::Verify]
        } else {
            &[WecomStep::Add, WecomStep::Verify]
        };
        steps.get(index).copied()
    }
}

/// What a WeCom friend request did, reported as the operation's `wecomOutcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WecomOutcome {
    /// CGI 667 added the person; contact sync brings the saved contact.
    Added,
    /// CGI 243 sent the verification request.
    RequestSent,
}

/// What one step's reply means for the request.
enum WecomReply {
    /// Send the next step. A lookup carries the record to save.
    Next(Option<Box<OpenImContactRecord>>),
    /// The request is finished.
    Done(WecomOutcome),
    /// WeChat refused the step with this code.
    Refused(i32),
}

/// The session a WeCom request's steps are sent on.
pub(super) struct ContactSession {
    pub(super) state: AccountState,
    pub(super) expected: Vec<u8>,
    pub(super) fence: SessionFence,
    pub(super) desired: Option<Vec<u8>>,
}

/// The code WeChat refused a request with, from either reply shape.
fn refused_code(error: &anyhow::Error) -> Option<i32> {
    wechat_protocol::ServiceRejected::find(error)
        .map(|rejected| rejected.code)
        .or_else(|| {
            error
                .chain()
                .find_map(|cause| cause.downcast_ref::<openim::OpenImServiceError>())
                .map(|rejected| rejected.service_code)
        })
}

fn wecom_reply(step: WecomStep, raw: &[u8], username: &str) -> Result<WecomReply> {
    let reply = match step {
        WecomStep::Lookup => openim::decode_contact_reply(raw, username)
            .map(|record| WecomReply::Next(Some(Box::new(record)))),
        WecomStep::Add => openim::decode_add(raw).map(|outcome| match outcome {
            OpenImAddOutcome::Added => WecomReply::Done(WecomOutcome::Added),
            OpenImAddOutcome::VerificationRequired => WecomReply::Next(None),
        }),
        WecomStep::Verify => wechat_protocol::decode_contact_request(raw)
            .map(|_| WecomReply::Done(WecomOutcome::RequestSent)),
    };
    reply.or_else(|error| refused_code(&error).map(WecomReply::Refused).ok_or(error))
}

/// The requests of a friend request to a WeCom person, or `None` when the
/// action is not a friend request to one.
pub(super) fn wecom_send(
    action: &ContactMutation,
    target: Option<&ContactRequestTarget>,
) -> Result<Option<WecomSend>> {
    let (
        ContactMutation::SendRequest {
            message, privacy, ..
        },
        Some(target),
    ) = (action, target)
    else {
        return Ok(None);
    };
    if !is_wecom(&target.username) {
        return Ok(None);
    }
    let hide = hide_their_posts(privacy.as_ref())?;
    Ok(Some(WecomSend {
        lookup: target.scene == crate::contact_cards::CONTACT_CARD_FRIEND_REQUEST_SCENE,
        add: openim::add_request(&target.username, &target.ticket)?,
        verify: openim::verify_request(&target.username, message, &target.ticket, hide)?,
    }))
}

/// CGI 853 for an incoming WeCom request, with the ticket the request's
/// `ticket` attribute carried.
pub(super) fn wecom_accept_rpc(
    target: &ContactRequestTarget,
    privacy: Option<&ContactPrivacySettings>,
) -> Result<ContactRpc> {
    openim::accept_request(&target.username, &target.ticket, hide_their_posts(privacy)?)
}

/// A WeCom card's `ticket` attribute, which Linux uses when the card has no
/// `antispamticket`. Longer than a WeCom request can carry is no ticket.
fn card_ticket(xml: &str) -> Option<String> {
    let document = roxmltree::Document::parse(xml.trim()).ok()?;
    let ticket = document.root_element().attribute("ticket")?;
    (!ticket.is_empty() && ticket.len() <= 16 * 1024 && !ticket.chars().any(char::is_control))
        .then(|| ticket.to_owned())
}

fn apply_openim_row(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    row: &OpenImContactRow,
    options: &wechat_profile::WriteOptions,
) -> wechat_profile::Result<()> {
    wechat_profile::apply_openim_contact(location, keys, row, options).map(drop)
}

fn openim_details(
    reader: &wechat_profile::ProfileReader,
    username: &str,
) -> wechat_profile::Result<Option<OpenImContactDetails>> {
    reader.openim_details(username)
}

impl Core {
    /// Save the row one 881 reply describes, as Linux does when a member's
    /// card opens.
    fn save_wecom_row(
        &self,
        account: &str,
        record: &OpenImContactRecord,
        intent: &str,
    ) -> Result<()> {
        let (location, keys) = self.profile_location_keys(account)?;
        let row = super::super::openim_contacts::contact_row(record);
        apply_openim_row(
            &location,
            &keys,
            &row,
            &self.write_options(account, intent)?,
        )?;
        // Linux fetches the person's company label after every 881 reply.
        self.queue_openim_labels(account, &record.app_id, &record.desc_wording_id)
    }

    /// Find a WeCom person with CGI 881: in `group`, or with the ticket saved
    /// in their row. Saves their row and returns a `recipientRef` like an
    /// ordinary search.
    pub(super) async fn search_wecom_contact(
        self: &Arc<Self>,
        account: &str,
        username: &str,
        group: Option<&str>,
    ) -> Result<Value> {
        if let Some(group) = group {
            ensure!(
                group.ends_with("@chatroom") && wechat_protocol::ordinary_identity(group).is_ok(),
                codes::ORDINARY_GROUP_REQUIRED
            );
        }
        let username = username.to_owned();
        let group = group.map(str::to_owned);
        self.session_request(account, "contact_search", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                core.wecom_lookup(&account, &username, group.as_deref(), &fence, &mut permit)
            })
            .await
        })
        .await
    }

    fn wecom_lookup(
        &self,
        account: &str,
        username: &str,
        group: Option<&str>,
        fence: &SessionFence,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<Value> {
        let ticket = match group {
            Some(_) => None,
            None => {
                let reader = self.profile_reader_owned(account)?;
                Some(
                    openim_details(&reader, username)?
                        .map(|details| details.antispam_ticket)
                        .filter(|ticket| !ticket.is_empty())
                        .context(codes::WECOM_CONTEXT_REQUIRED)?,
                )
            }
        };
        let mut state = self.session_state(account, fence)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = self.store.runtime(account, "desired")?;
        let raw = permit.transfer(self, account, || {
            self.account_upstream(account)?.lookup_openim_contact_raw(
                &mut state,
                username,
                group,
                ticket.as_deref(),
            )
        })?;
        self.store.put_runtime(
            account,
            "contact-search-receipt",
            &self.vault.seal(account, "contact-search-receipt", &raw)?,
        )?;
        self.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
        let record = openim::decode_contact_reply(&raw, username).map_err(|error| {
            if refused_code(&error).is_some() && !wechat_protocol::is_session_rejected(&error) {
                anyhow::anyhow!(codes::CONTACT_DISCOVERY_REJECTED)
            } else {
                error
            }
        })?;
        self.save_wecom_row(account, &record, "contact-search")?;
        let expires = wechat_store::unix_seconds() + 600;
        let display = [&record.remark, &record.nickname]
            .into_iter()
            .find(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| username.to_owned());
        let recipient = Recipient {
            target: ContactRequestTarget {
                username: username.to_owned(),
                ticket: record.antispam_ticket.clone(),
                scene: GROUP_MEMBER_SCENE,
            },
            query: display.clone(),
            session: digest(&state.session_key),
            epoch: self.store.runtime(account, "logout-epoch")?,
            expires,
        };
        let reader = self.profile_reader_owned(account)?;
        let existing = match reader.contact_request(username) {
            Ok(row) => Some(self.request_view(account, &row)?),
            Err(wechat_profile::ProfileError::NotCached) => None,
            Err(error) => return Err(error.into()),
        };
        let contact_id = reader
            .contact_for_request(username)?
            .filter(flag)
            .map(|contact| contact.username);
        let reference = if recipient.target.ticket.is_empty() {
            None
        } else {
            let sealed = self.vault.seal(
                account,
                "contact-recipient",
                &serde_json::to_vec(&recipient)?,
            )?;
            Some(URL_SAFE_NO_PAD.encode(sealed))
        };
        Ok(
            json!({"displayName":display,"recipientRef":reference,"expiresAt":expires,"source":"wecom","request":existing,"contactId":contact_id}),
        )
    }

    /// The `recipientRef` of an unsaved person's card: a personal card's
    /// `antispamticket`; for a WeCom card its `antispamticket`, else its
    /// `ticket`, as Linux's card click handler takes them.
    pub(crate) fn contact_card_recipient_ref(
        &self,
        account: &str,
        card: &crate::contact_cards::ParsedContactCard,
        xml: &str,
    ) -> Option<String> {
        let ticket = match card.card_kind {
            crate::ContactCardKind::Personal => card.antispam_ticket.clone(),
            crate::ContactCardKind::Wecom if is_wecom(&card.raw_username) => {
                card.antispam_ticket.clone().or_else(|| card_ticket(xml))
            }
            _ => None,
        }?;
        self.seal_contact_card_recipient(
            account,
            &card.raw_username,
            &ticket,
            card.nickname.as_deref().unwrap_or(""),
        )
        .ok()
        .flatten()
    }

    /// Send the steps of a WeCom friend request in order. Each step is marked
    /// begun in the store before it is sent, and its reply is sealed before it
    /// is read, so a restart with a step under way ends as `needs_review` and
    /// nothing is sent twice.
    pub(super) fn execute_wecom_send(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        mut receipts: Receipts,
        mut session: ContactSession,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<()> {
        let wecom = attempt
            .wecom
            .as_ref()
            .context(codes::CONTACT_TARGET_MISSING)?;
        let target = attempt
            .target
            .as_ref()
            .context(codes::CONTACT_TARGET_MISSING)?;
        loop {
            let index = self.store.contact_mutation(account, id)?.step;
            let step = wecom.step(index).context(codes::CONTACT_STEP_CONFLICT)?;
            ensure!(
                self.store.begin_contact_step(
                    account,
                    id,
                    index,
                    &session.expected,
                    attempt.epoch.as_deref(),
                    &attempt.owner
                )?,
                codes::CONTACT_STEP_CONFLICT
            );
            let reply = permit.transfer(self, account, || {
                let upstream = self.account_upstream(account)?;
                match step {
                    WecomStep::Lookup => upstream.lookup_openim_contact_raw(
                        &mut session.state,
                        &target.username,
                        None,
                        Some(&target.ticket),
                    ),
                    WecomStep::Add => upstream.contact_rpc_raw(&mut session.state, &wecom.add),
                    WecomStep::Verify => {
                        upstream.contact_rpc_raw(&mut session.state, &wecom.verify)
                    }
                }
            })?;
            receipts.wecom_replies.push(reply);
            receipts.time = Some(wechat_store::unix_seconds());
            let sealed = self.vault.seal(
                account,
                &purpose(id, "receipts"),
                &serde_json::to_vec(&receipts)?,
            )?;
            self.store
                .receive_contact_step(account, id, index, &sealed)?;
            self.save_network_state(
                account,
                &session.state,
                &session.expected,
                &session.fence,
                session.desired.as_deref(),
            )?;
            let raw = receipts
                .wecom_replies
                .last()
                .context(codes::CONTACT_REPLY_MISSING)?;
            let WecomReply::Next(record) = wecom_reply(step, raw, &target.username)? else {
                return self.finish_contact(account, id, attempt, &mut receipts);
            };
            if let Some(record) = record {
                self.save_wecom_row(account, &record, id)?;
            }
            let mut op = self.store.contact_mutation(account, id)?.operation;
            op.updated_at = now();
            self.store
                .advance_contact_mutation(&op, "queued", index + 1)?;
            // A reply can change the session's cookie: continue from the
            // session it saved, which must still be the fenced one.
            session.state = self.session_state(account, &session.fence)?;
            session.expected = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
        }
    }

    /// Record a WeCom friend request's outcome from the reply of its last
    /// begun step. A step without a saved reply, or one whose next step was
    /// never sent, leaves the operation for review: repair never sends.
    ///
    /// Linux writes nothing locally when 667 adds the person (contact sync
    /// brings the saved contact) or when 243 succeeds: it inserts no request
    /// row, and only copies the dialog's remark onto an existing one, which
    /// this API doesn't take, so that update is left out.
    pub(super) fn finish_wecom_send(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &Receipts,
    ) -> Result<()> {
        let wecom = attempt
            .wecom
            .as_ref()
            .context(codes::CONTACT_TARGET_MISSING)?;
        let target = attempt
            .target
            .as_ref()
            .context(codes::CONTACT_TARGET_MISSING)?;
        let record = self.store.contact_mutation(account, id)?;
        if receipts.wecom_replies.len() != record.step + 1
            || !matches!(
                record.phase.as_str(),
                "received" | "needs_review" | "projecting"
            )
        {
            return Ok(());
        }
        let step = wecom
            .step(record.step)
            .context(codes::CONTACT_STEP_CONFLICT)?;
        let raw = receipts
            .wecom_replies
            .last()
            .context(codes::CONTACT_REPLY_MISSING)?;
        let reply = wecom_reply(step, raw, &target.username)?;
        let mut op = record.operation;
        op.result["peerId"] = json!(target.username);
        match reply {
            WecomReply::Next(_) => return Ok(()),
            WecomReply::Refused(code) => {
                op.result["serviceCode"] = json!(code);
                op.result["remoteOutcome"] = json!("rejected");
                op.result["profileProjection"] = json!("not_applicable");
                op.state = "failed".into();
            }
            WecomReply::Done(outcome) => {
                op.result["serviceCode"] = json!(0);
                op.result["remoteOutcome"] = json!("accepted");
                op.result["wecomOutcome"] = json!(outcome);
                op.result["profileProjection"] = json!(if outcome == WecomOutcome::Added {
                    "awaiting_contact_sync"
                } else {
                    "complete"
                });
                op.state = "succeeded".into();
            }
        }
        op.updated_at = now();
        // Keep the projection pending until the final write: a stop between
        // the two writes leaves a row that repair finishes (it lists
        // `projecting` rows whose projection is still pending).
        let mut projecting = op.clone();
        projecting.result["profileProjection"] = json!("pending");
        self.store
            .advance_contact_mutation(&projecting, "projecting", record.step)?;
        let phase = op.state.clone();
        self.store
            .advance_contact_mutation(&op, &phase, record.step)?;
        if phase == "succeeded" {
            self.reconcile_contact_mutation(account, id, attempt, &op)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "contact_wecom_tests.rs"]
mod tests;
