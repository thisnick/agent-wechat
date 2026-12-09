//! Contact mutations: what can be asked, admission against the canonical rows
//! and idempotency keys, and the single WeChat request each one submits. Label
//! edits take no key from the caller; each request gets its own. A friend
//! request to a WeCom person sends up to three requests, one step at a time
//! (`contact_wecom.rs`). `contact_mutation_finish.rs` reads the reply and
//! saves the result.
use super::*;

/// Account contact/request mutation; requests refer to exact opaque handles and versions.
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ContactMutation {
    /// Send one greeting using an account-bound discovery handle.
    SendRequest {
        recipient_ref: String,
        message: String,
        /// Optional relationship privacy selections for this request.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        privacy: Option<ContactPrivacySettings>,
    },
    /// Accept exactly the inspected request version.
    AcceptRequest {
        id: String,
        expected_version: String,
        /// Optional relationship privacy selections for acceptance.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        privacy: Option<ContactPrivacySettings>,
    },
    /// Delete local per-peer history without a server rejection.
    DeleteRequest {
        id: String,
        expected_version: String,
    },
    /// Remove membership while preserving chat history.
    RemoveContact { username: String },
    /// Change the inspected canonical contact's relationship privacy selections.
    UpdatePrivacy {
        /// Exact saved ordinary contact identity.
        username: String,
        /// Desired relationship privacy selections.
        privacy: ContactPrivacySettings,
        /// Version returned by the canonical privacy read.
        expected_version: String,
    },
    /// Set or clear the inspected canonical contact's personal remark.
    UpdateRemark {
        /// Exact saved ordinary contact identity.
        username: String,
        /// New remark; `None` clears it.
        remark: Option<String>,
        /// Contact version returned with the contact.
        expected_version: String,
    },
    /// Create one contact label, or return the label that already has the name.
    CreateLabel {
        /// New label's name.
        name: String,
    },
    /// Rename one saved contact label.
    RenameLabel {
        /// Saved label ID.
        label_id: u32,
        /// New name; not the name of another saved label.
        name: String,
    },
    /// Delete one saved contact label.
    DeleteLabel {
        /// Saved label ID.
        label_id: u32,
    },
    /// Pin or mute a WeCom contact's chat (CGI 806), or star or block a
    /// contact, ordinary (CGI 681) or WeCom (CGI 806). Ordinary chats are
    /// pinned and muted through the group route's oplog requests instead.
    SetContactFlag {
        /// Exact contact identity.
        username: String,
        /// Which setting to change.
        flag: super::wecom_edits::ContactFlag,
        /// The desired state.
        on: bool,
        /// Contact version returned with the contact, for a star or block
        /// from `PATCH /contacts/{id}`; the thread routes send none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_version: Option<String>,
    },
    /// Replace the inspected canonical contact's labels.
    SetLabels {
        /// Exact saved ordinary contact identity.
        username: String,
        /// Complete new set of saved label IDs; empty removes all labels.
        label_ids: Vec<u32>,
        /// Contact version returned with the contact.
        expected_version: String,
    },
}
impl ContactMutation {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::SendRequest { .. } => "send_request",
            Self::AcceptRequest { .. } => "accept_request",
            Self::DeleteRequest { .. } => "delete_request",
            Self::RemoveContact { .. } => "remove_contact",
            Self::UpdatePrivacy { .. } => "update_privacy",
            Self::UpdateRemark { .. } => "update_remark",
            Self::CreateLabel { .. } => "create_label",
            Self::RenameLabel { .. } => "rename_label",
            Self::DeleteLabel { .. } => "delete_label",
            Self::SetLabels { .. } => "set_labels",
            // The thread routes' action names, so their clients see the
            // same operation for a WeCom chat as for any other chat.
            Self::SetContactFlag { flag, .. } => match flag {
                super::wecom_edits::ContactFlag::Pin => "pin",
                super::wecom_edits::ContactFlag::Mute => "mute",
                super::wecom_edits::ContactFlag::Star => "star",
                super::wecom_edits::ContactFlag::Block => "block",
            },
        }
    }
}

/// Supported updates to an existing contact, checked against its canonical version.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContactUpdate {
    /// Complete desired relationship privacy selections, when changing privacy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<ContactPrivacySettings>,
    /// New personal remark when present: a string sets it and `null` clears it.
    #[serde(
        default,
        deserialize_with = "present_remark",
        skip_serializing_if = "Option::is_none"
    )]
    pub remark: Option<Option<String>>,
    /// Complete new set of label IDs when present; empty removes all labels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_ids: Option<Vec<u32>>,
    /// Star or unstar the contact when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    /// Block or unblock the contact when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<bool>,
    /// Version returned with the contact.
    pub expected_version: String,
}
/// Distinguish an explicit `null` remark (clear) from an absent one (unchanged).
fn present_remark<'de, D>(deserializer: D) -> std::result::Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}
#[derive(Serialize, Deserialize)]
pub(super) struct Attempt {
    pub(super) action: ContactMutation,
    pub(super) rpc: Option<ContactRpc>,
    pub(super) target: Option<ContactRequestTarget>,
    pub(super) own: String,
    pub(super) uin: u32,
    pub(super) generation: String,
    pub(super) owner: String,
    pub(super) epoch: Option<Vec<u8>>,
    /// For a contact's labels: the saved set already equalled the requested
    /// one when admitted. The request is sent anyway, since the saved copy can
    /// lag a change made on another device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) label_set_unchanged: bool,
    /// For a friend request to a WeCom person: its requests, sent one step at
    /// a time instead of `rpc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) wecom: Option<super::wecom::WecomSend>,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Receipts {
    pub(super) reply: Option<Vec<u8>>,
    pub(super) stage: Option<StagedContactRequest>,
    pub(super) time: Option<i64>,
    /// A label create that found a label with its name in the list fetched
    /// from WeChat just before sending: that label. Nothing was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reused_label: Option<wechat_protocol::contact_labels::ContactLabel>,
    /// A WeCom friend request: the raw reply of each step, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) wecom_replies: Vec<Vec<u8>>,
}

impl Core {
    /// Admit one contact mutation using existing account and idempotency fences.
    pub(crate) async fn mutate_contact(
        self: &Arc<Self>,
        account: &str,
        action: ContactMutation,
        key: &str,
    ) -> Result<Operation> {
        ensure!(
            !self.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        let operation_guard = self.lock_operation(account, "group_recall").await?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        let key = key.to_owned();
        let (op, created, guard) = blocking(move || {
            let (op, new) = core.admit_contact(&account, action, &key)?;
            Ok((op, new, guard))
        })
        .await?;
        if created {
            let core = self.clone();
            let account = op.account_id.clone();
            let id = op.id.clone();
            tokio::spawn(async move {
                let worker = core.clone();
                let a = account.clone();
                let i = id.clone();
                let result = blocking(move || {
                    let _operation = operation_guard;
                    let mut permit = crate::account_network::AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    };
                    worker.execute_contact(&a, &i, &mut permit)
                })
                .await;
                if let Err(error) = result {
                    let code = privacy_hold_code(&error);
                    if let Ok(guard) = core.lock_account(&account).await {
                        let _ = blocking(move || {
                            let _guard = guard;
                            core.hold_contact(&account, &id, code)
                        })
                        .await;
                    }
                }
            });
        }
        Ok(op)
    }
    pub(super) fn admit_contact(
        &self,
        account: &str,
        action: ContactMutation,
        key: &str,
    ) -> Result<(Operation, bool)> {
        let hash = digest(&serde_json::to_vec(&action)?);
        if let Some(old) = self
            .store
            .contact_mutation_by_key(account, key, Some(&hash))?
        {
            return Ok((old.operation, false));
        }
        self.ensure_contact_privacy_guard_capacity(account, &action, None)?;
        let state = self.account_state(account)?;
        let (rpc, target) = self.contact_mutation_rpc(account, &action, &state)?;
        let wecom = super::wecom::wecom_send(&action, target.as_ref())?;
        let label_set_unchanged = self.label_set_unchanged(account, &action)?;
        self.write_options(account, "contact-admission")?;
        let (cipher, epoch) = self.authorized_contact_admission(account)?;
        let stamp = now();
        let mut op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: "contact_mutation".into(),
            state: "queued".into(),
            result: json!({"action":action.name(),"remoteOutcome":"not_attempted","profileProjection":"pending","retryable":false}),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        if let ContactMutation::SetContactFlag { username, .. } = &action {
            // The thread routes name the chat they changed.
            op.result["targetId"] = json!(username);
        }
        let attempt = Attempt {
            action,
            rpc,
            target,
            own: state.own_username.clone(),
            uin: state.uin,
            generation: digest(&cipher),
            owner: self.ownership_generation.clone(),
            epoch,
            label_set_unchanged,
            wecom,
        };
        self.store.create_contact_mutation(
            &op,
            key,
            &hash,
            &self.vault.seal(
                account,
                &purpose(&op.id, "request"),
                &serde_json::to_vec(&attempt)?,
            )?,
            &self.vault.seal(
                account,
                &purpose(&op.id, "receipts"),
                &serde_json::to_vec(&Receipts::default())?,
            )?,
        )
    }
    /// The one WeChat request a mutation submits (`None` when WeChat already
    /// has the requested value) and the friend request target it addresses.
    fn contact_mutation_rpc(
        &self,
        account: &str,
        action: &ContactMutation,
        state: &AccountState,
    ) -> Result<(Option<ContactRpc>, Option<ContactRequestTarget>)> {
        let mut target = None;
        let rpc = match action {
            ContactMutation::SendRequest {
                recipient_ref,
                message,
                privacy,
            } => {
                let resolved = self.recipient(account, recipient_ref, state)?;
                if privacy.is_some() {
                    self.ensure_no_pending_contact_privacy(account, &resolved.target.username)?;
                    self.ensure_no_active_contact_privacy(
                        account,
                        &resolved.target.username,
                        None,
                    )?;
                }
                // A WeCom person's requests are prepared by `wecom_send`.
                let rpc = if super::wecom::is_wecom(&resolved.target.username) {
                    None
                } else {
                    Some(wechat_protocol::send_contact_request_rpc(
                        state,
                        &SendContactRequest {
                            target: resolved.target.clone(),
                            message: message.clone(),
                            privacy: *privacy,
                        },
                    )?)
                };
                target = Some(resolved.target);
                rpc
            }
            // Deleting history that is already gone changes nothing, so a
            // repeated delete succeeds.
            ContactMutation::DeleteRequest { id, .. }
                if self.request_history_gone(account, id)? =>
            {
                None
            }
            ContactMutation::AcceptRequest {
                id,
                expected_version,
                ..
            }
            | ContactMutation::DeleteRequest {
                id,
                expected_version,
            } => {
                let row = self
                    .profile_reader_owned(account)?
                    .contact_request(&request_username(id)?)?;
                ensure!(
                    &row.version == expected_version,
                    codes::STALE_CONTACT_REQUEST
                );
                if matches!(action, ContactMutation::AcceptRequest { .. }) {
                    if matches!(
                        action,
                        ContactMutation::AcceptRequest {
                            privacy: Some(_),
                            ..
                        }
                    ) {
                        self.ensure_no_pending_contact_privacy(account, &row.username)?;
                        self.ensure_no_active_contact_privacy(account, &row.username, None)?;
                    }
                    ensure!(
                        self.request_view(account, &row)?["actionable"] == true,
                        codes::CONTACT_REQUEST_NOT_ACTIONABLE
                    );
                    let t = ContactRequestTarget {
                        username: row.username,
                        ticket: row.ticket,
                        scene: row.scene,
                    };
                    let privacy = match action {
                        ContactMutation::AcceptRequest { privacy, .. } => *privacy,
                        _ => None,
                    };
                    let rpc = if super::wecom::is_wecom(&t.username) {
                        super::wecom::wecom_accept_rpc(&t, privacy.as_ref())?
                    } else {
                        wechat_protocol::accept_contact_request_rpc(
                            state,
                            &AcceptContactRequest {
                                target: t.clone(),
                                privacy,
                            },
                        )?
                    };
                    target = Some(t);
                    Some(rpc)
                } else {
                    None
                }
            }
            ContactMutation::RemoveContact { username } if super::wecom::is_wecom(username) => {
                self.wecom_remove_rpc(account, username)?
            }
            ContactMutation::RemoveContact { username } => {
                let contact = self.profile_reader_owned(account)?.contact(username)?;
                ensure!(
                    !contact.is_group
                        && username != &state.own_username
                        && !matches!(username.as_str(), "filehelper" | "weixin"),
                    codes::ORDINARY_CONTACT_REQUIRED
                );
                // Someone already removed is left as they are, so a repeated
                // removal succeeds without sending anything.
                flag(&contact)
                    .then(|| wechat_protocol::remove_contact_request(username))
                    .transpose()?
            }
            ContactMutation::UpdatePrivacy {
                username,
                privacy,
                expected_version,
            } => self.privacy_rpc(account, username, privacy, expected_version, state)?,
            ContactMutation::UpdateRemark {
                username,
                remark,
                expected_version,
            } if super::wecom::is_wecom(username) => {
                self.wecom_remark_rpc(account, username, remark.as_deref(), expected_version)?
            }
            ContactMutation::UpdateRemark {
                username,
                remark,
                expected_version,
            } => self.remark_rpc(account, username, remark.as_deref(), expected_version)?,
            ContactMutation::SetContactFlag {
                username,
                flag,
                on,
                expected_version,
            } => self.flag_rpc(account, username, *flag, *on, expected_version.as_deref())?,
            // Linux offers no labels for WeCom contacts and stores none.
            ContactMutation::SetLabels { username, .. } if super::wecom::is_wecom(username) => {
                bail!(codes::WECOM_LABELS_UNSUPPORTED)
            }
            ContactMutation::CreateLabel { .. }
            | ContactMutation::RenameLabel { .. }
            | ContactMutation::DeleteLabel { .. }
            | ContactMutation::SetLabels { .. } => {
                self.label_mutation_rpc(account, action, state)?
            }
        };
        Ok((rpc, target))
    }
    /// The remark write for `username`, built from WeChat's current record.
    fn remark_rpc(
        &self,
        account: &str,
        username: &str,
        remark: Option<&str>,
        expected_version: &str,
    ) -> Result<Option<ContactRpc>> {
        self.current_contact_privacy(account, username, Some(expected_version))?;
        self.ensure_no_active_contact_privacy(account, username, None)?;
        let record = self.current_wechat_record(account, username)?;
        let desired = remark.unwrap_or("");
        Ok(if record.remark.as_deref().unwrap_or("") == desired {
            None
        } else {
            Some(wechat_protocol::contact_remark_request(&record, desired)?)
        })
    }
    /// WeChat's current copy of an ordinary contact, for a write that copies
    /// the whole record, flags included, rather than the saved row. Refuses
    /// a signed-out or stopped account before contacting WeChat.
    pub(super) fn current_wechat_record(
        &self,
        account: &str,
        username: &str,
    ) -> Result<wechat_protocol::ContactRecord> {
        self.authorized_contact_admission(account)?;
        let reply = self
            .metadata_contact_reply(account, &[username.to_owned()])
            .map_err(|error| {
                if error.to_string().contains("auth_required") {
                    error
                } else {
                    anyhow::anyhow!(codes::CONTACT_SNAPSHOT_UNAVAILABLE)
                }
            })?;
        ensure!(
            reply.value.contacts.len() == 1
                && reply.value.contacts[0].username == username
                && reply.value.results.iter().all(|result| *result == 0),
            codes::CONTACT_SNAPSHOT_UNAVAILABLE
        );
        reply
            .value
            .contacts
            .into_iter()
            .next()
            .context(codes::CONTACT_SNAPSHOT_UNAVAILABLE)
    }
    /// The relationship privacy request against the inspected version. A
    /// change already in place sends nothing, even against an older version,
    /// so a repeated change succeeds.
    fn privacy_rpc(
        &self,
        account: &str,
        username: &str,
        privacy: &ContactPrivacySettings,
        expected_version: &str,
        state: &AccountState,
    ) -> Result<Option<ContactRpc>> {
        let before = self.current_contact_privacy(account, username, None)?;
        if before.privacy != *privacy {
            ensure!(
                before.version == expected_version,
                codes::STALE_CONTACT_PRIVACY
            );
        }
        self.ensure_no_active_contact_privacy(account, username, None)?;
        if before.privacy == *privacy {
            return Ok(None);
        }
        Ok(Some(wechat_protocol::contact_privacy_request(
            state,
            username,
            &before.privacy,
            privacy,
        )?))
    }
    /// Whether a request's history is already gone from the profile.
    fn request_history_gone(&self, account: &str, id: &str) -> Result<bool> {
        match self
            .profile_reader_owned(account)?
            .contact_request(&request_username(id)?)
        {
            Ok(_) => Ok(false),
            Err(wechat_profile::ProfileError::NotCached) => Ok(true),
            Err(error) => Err(error.into()),
        }
    }
    /// The account's saved login and connection must be current before a
    /// mutation is admitted; returns the authorization cipher and logout epoch.
    pub(super) fn authorized_contact_admission(
        &self,
        account: &str,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        let cipher = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let epoch = self.store.runtime(account, "logout-epoch")?;
        ensure!(
            self.store
                .saved_login_authorization_current(account, &cipher, epoch.as_deref())?
                && self.store.runtime(account, "desired")?.as_deref() == Some(b"connected")
                && self
                    .store
                    .runtime(account, "validated-generation")?
                    .as_deref()
                    == Some(self.ownership_generation.as_bytes()),
            codes::AUTH_REQUIRED
        );
        Ok((cipher, epoch))
    }
    /// The account's session and saved login, checked against the ones the
    /// mutation was admitted under.
    fn contact_attempt_session(
        &self,
        account: &str,
        attempt: &Attempt,
    ) -> Result<(AccountState, Vec<u8>)> {
        let state = self.account_state(account)?;
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        ensure!(
            attempt.owner == self.ownership_generation
                && attempt.generation == digest(&expected)
                && attempt.own == state.own_username
                && attempt.uin == state.uin,
            codes::AUTHORIZATION_GENERATION_CHANGED
        );
        Ok((state, expected))
    }
    pub(super) fn load_contact_attempt(
        &self,
        record: &wechat_store::StoredContactMutation,
    ) -> Result<(Attempt, Receipts)> {
        let account = &record.operation.account_id;
        let id = &record.operation.id;
        let a: Attempt = serde_json::from_slice(&self.vault.open_record(
            account,
            &purpose(id, "request"),
            &record.encrypted_request,
        )?)?;
        let r = serde_json::from_slice(&self.vault.open_record(
            account,
            &purpose(id, "receipts"),
            &record.encrypted_receipts,
        )?)?;
        ensure!(
            record.operation.kind == "contact_mutation"
                && record.operation.result["action"] == a.action.name(),
            codes::CONTACT_OPERATION_IDENTITY_CONFLICT
        );
        Ok((a, r))
    }
    pub(super) fn hold_contact(
        &self,
        account: &str,
        id: &str,
        code: Option<&str>,
    ) -> Result<Operation> {
        let record = self.store.contact_mutation(account, id)?;
        let mut op = record.operation;
        if matches!(
            record.phase.as_str(),
            "queued" | "submitting" | "received" | "projecting"
        ) {
            let phase = if record.phase == "queued" {
                "failed"
            } else {
                "needs_review"
            };
            op.state = phase.into();
            op.result["code"] = json!(code.unwrap_or("contact_operation_interrupted"));
            op.updated_at = now();
            self.store
                .advance_contact_mutation(&op, phase, record.step)?;
        }
        Ok(op)
    }
    pub(super) fn execute_contact(
        &self,
        account: &str,
        id: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
    ) -> Result<()> {
        let record = self.store.contact_mutation(account, id)?;
        if record.phase != "queued" {
            return Ok(());
        }
        let (attempt, mut receipts) = self.load_contact_attempt(&record)?;
        self.ensure_contact_privacy_guard_capacity(account, &attempt.action, Some(id))?;
        if matches!(attempt.action, ContactMutation::SendRequest { .. }) {
            self.ensure_request_database(account, id)?;
        }
        let (mut state, mut expected) = self.contact_attempt_session(account, &attempt)?;
        let fence = self.session_fence(account)?;
        if let ContactMutation::CreateLabel { name } = &attempt.action {
            receipts.reused_label = self.existing_label_before_create(account, name, permit)?;
            // The list reply can change the session's cookie: continue from the
            // session it saved, which must still be the one checked above.
            state = self.session_state(account, &fence)?;
            expected = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
        }
        let desired = self.store.runtime(account, "desired")?;
        // Recheck the request version after queueing and before submitting.
        if let ContactMutation::AcceptRequest {
            id,
            expected_version,
            ..
        }
        | ContactMutation::DeleteRequest {
            id,
            expected_version,
        } = &attempt.action
        {
            let gone = matches!(attempt.action, ContactMutation::DeleteRequest { .. })
                && self.request_history_gone(account, id)?;
            if !gone {
                let row = self
                    .profile_reader_owned(account)?
                    .contact_request(&request_username(id)?)?;
                ensure!(
                    &row.version == expected_version,
                    codes::STALE_CONTACT_REQUEST
                );
            }
        }
        if let ContactMutation::UpdatePrivacy {
            username,
            expected_version,
            ..
        }
        | ContactMutation::UpdateRemark {
            username,
            expected_version,
            ..
        } = &attempt.action
        {
            // Only a change that sends something is checked again: one that
            // was already in place sends nothing.
            if attempt.rpc.is_some() {
                if super::wecom::is_wecom(username) {
                    self.current_wecom_contact(account, username, expected_version)?;
                } else {
                    self.current_contact_privacy(account, username, Some(expected_version))?;
                }
                self.ensure_no_active_contact_privacy(account, username, Some(id))?;
            }
        }
        self.recheck_ordinary_mark(account, id, &attempt)?;
        self.check_label_mutation(account, &attempt.action)?;
        if matches!(
            &attempt.action,
            ContactMutation::SendRequest {
                privacy: Some(_),
                ..
            } | ContactMutation::AcceptRequest {
                privacy: Some(_),
                ..
            }
        ) {
            let username = &attempt
                .target
                .as_ref()
                .context(codes::CONTACT_TARGET_MISSING)?
                .username;
            self.ensure_no_pending_contact_privacy(account, username)?;
            self.ensure_no_active_contact_privacy(account, username, Some(id))?;
        }
        if attempt.wecom.is_some() {
            let session = super::wecom::ContactSession {
                state,
                expected,
                fence,
                desired,
            };
            return self.execute_wecom_send(account, id, &attempt, receipts, session, permit);
        }
        ensure!(
            self.store.begin_contact_step(
                account,
                id,
                0,
                &expected,
                attempt.epoch.as_deref(),
                &attempt.owner
            )?,
            codes::CONTACT_STEP_CONFLICT
        );
        receipts.reply = if let (Some(rpc), None) = (&attempt.rpc, &receipts.reused_label) {
            let reply = permit.transfer(self, account, || {
                // Through the account upstream, so the simulator can serve contact edits.
                self.account_upstream(account)?
                    .contact_rpc_raw(&mut state, rpc)
            });
            Some(reply.inspect_err(|_| {
                self.queue_label_refresh_after_edit(account, &attempt.action);
            })?)
        } else {
            None
        };
        receipts.time = Some(wechat_store::unix_seconds());
        self.store.receive_contact_step(
            account,
            id,
            0,
            &self.vault.seal(
                account,
                &purpose(id, "receipts"),
                &serde_json::to_vec(&receipts)?,
            )?,
        )?;
        self.save_network_state(account, &state, &expected, &fence, desired.as_deref())?;
        self.refetch_labels_after_edit(account, &attempt, &receipts, permit)?;
        self.finish_contact(account, id, &attempt, &mut receipts)
    }
}
