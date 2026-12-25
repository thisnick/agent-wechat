//! Finishing a contact mutation: reading WeChat's sealed reply, saving the
//! result, and settling operations that wait for contact sync.
use super::*;
use wechat_protocol::byp_sync::is_clawbot_chat;

/// The `profileProjection` (and `relationship`) an operation reports while it
/// waits for a contact record to show its outcome.
pub(in crate::runtime) const AWAITING_CONTACT_SYNC: &str = "awaiting_contact_sync";

impl Core {
    pub(super) fn finish_contact(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &mut Receipts,
    ) -> Result<()> {
        if attempt.wecom.is_some() {
            return self.finish_wecom_send(account, id, attempt, receipts);
        }
        let record = self.store.contact_mutation(account, id)?;
        // A pinned WeCom chat's fold ends at its unpin, step 1.
        let step = record.step;
        let mut op = record.operation;
        if !self.record_contact_remote_outcome(account, id, attempt, receipts, &mut op)?
            || !self.record_wecom_unpin_outcome(account, id, attempt, receipts, &mut op)?
        {
            return Ok(());
        }
        self.store
            .advance_contact_mutation(&op, "projecting", step)?;
        self.project_contact_mutation(account, id, attempt, receipts, &mut op)?;
        // A WeCom remark, pin or mute lands only when sync shows it, as on Linux.
        let wecom_edit = super::wecom_edits::wecom_edit_target(&attempt.action).is_some();
        // A removal of someone already removed sends nothing and has nothing
        // to wait for.
        let awaits_contact_sync = matches!(attempt.action, ContactMutation::AcceptRequest { .. })
            || (matches!(
                attempt.action,
                ContactMutation::UpdatePrivacy { .. }
                    | ContactMutation::RemoveContact { .. }
                    | ContactMutation::FollowOfficialAccount { .. }
            ) || wecom_edit)
                && attempt.rpc.is_some();
        let awaits_remark_refresh = match &attempt.action {
            ContactMutation::UpdateRemark { username, .. }
            | ContactMutation::UpdateDescription { username, .. }
                if !wecom_edit =>
            {
                self.remark_refresh_pending(account, username)?
            }
            _ => false,
        };
        // A label edit's projection is already set from what it changed.
        if !super::label_edits::label_edit(&attempt.action) {
            op.result["profileProjection"] = json!(if matches!(
                attempt.action,
                ContactMutation::ClickOfficialAccountMenu { .. }
            ) {
                "not_applicable"
            } else if awaits_contact_sync {
                AWAITING_CONTACT_SYNC
            } else if awaits_remark_refresh {
                "awaiting_contact_refresh"
            } else {
                "complete"
            });
        }
        op.state = "succeeded".into();
        op.updated_at = now();
        self.store
            .advance_contact_mutation(&op, "succeeded", step)?;
        if wecom_edit && attempt.rpc.is_some() {
            self.supersede_wecom_edits(account, id, &attempt.action)?;
            self.supersede_unpinned(account, id, attempt)?;
        }
        self.reconcile_contact_mutation(account, id, attempt, &op)
    }
    /// Read WeChat's sealed reply into the operation. Returns false when WeChat
    /// refused the change, after recording the operation as failed.
    fn record_contact_remote_outcome(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &Receipts,
        op: &mut Operation,
    ) -> Result<bool> {
        if let (Some(rpc), None) = (&attempt.rpc, &receipts.reused_label) {
            let raw = receipts
                .reply
                .as_deref()
                .context(codes::CONTACT_REPLY_MISSING)?;
            let mut partial = false;
            let accepted = if rpc.cgi == 3990 {
                let result = wechat_protocol::decode_contact_privacy_reply(rpc, raw)?;
                op.result["serviceCode"] = json!(result.service_code);
                op.result["itemCodes"] = json!(result.item_codes);
                op.result["partial"] = json!(result.partial);
                partial = result.partial;
                result.accepted
            } else if rpc.cgi == 681 {
                let r = wechat_protocol::decode_group_mutation(
                    &wechat_protocol::GroupRpc {
                        cgi: rpc.cgi,
                        path: rpc.path.clone(),
                        body: rpc.body.clone(),
                        opcode: Some(match attempt.action {
                            ContactMutation::UpdateRemark { .. }
                            | ContactMutation::SetContactFlag { .. }
                            | ContactMutation::SetOfficialAccountStar { .. } => 2,
                            ContactMutation::UpdateDescription { .. } => 54,
                            _ => 4,
                        }),
                    },
                    raw,
                    &[],
                )?;
                ensure!(!r.uncertain, codes::CONTACT_REPLY_UNVERIFIED);
                r.accepted
            } else if matches!(
                attempt.action,
                ContactMutation::FollowOfficialAccount { .. }
            ) && rpc.cgi == 137
            {
                let raw_fields = wechat_protocol::protobuf::decode(raw)?;
                let code = wechat_protocol::protobuf::base_code(&raw_fields)?;
                op.result["serviceCode"] = json!(code);
                if code == 0 {
                    if let Ok(decoded) =
                        wechat_protocol::official_accounts::decode_follow_official_account(raw)
                    {
                        if let Some(canonical) = decoded.username.filter(|u| {
                            crate::official_accounts::validate_official_account_id(u).is_ok()
                        }) {
                            op.result["accountId"] = json!(canonical);
                            op.result["peerId"] = json!(canonical);
                        }
                    }
                    true
                } else {
                    false
                }
            } else if matches!(
                attempt.action,
                ContactMutation::ClickOfficialAccountMenu { .. }
            ) && rpc.cgi == wechat_protocol::official_accounts::CLICK_COMMAND_CGI
            {
                match wechat_protocol::official_accounts::decode_click_official_account_menu(raw) {
                    Ok(()) => {
                        op.result["serviceCode"] = json!(0);
                        true
                    }
                    Err(error) => {
                        if let Some(rejected) = wechat_protocol::ServiceRejected::find(&error) {
                            op.result["serviceCode"] = json!(rejected.code);
                            if rejected.is_session_rejected() {
                                op.result["code"] = json!("auth_required");
                            }
                            false
                        } else {
                            return Err(error.context(codes::CONTACT_REPLY_UNVERIFIED));
                        }
                    }
                }
            } else {
                let code =
                    wechat_protocol::protobuf::base_code(&wechat_protocol::protobuf::decode(raw)?)?;
                op.result["serviceCode"] = json!(code);
                code == 0
            };
            op.result["remoteOutcome"] = json!(if partial {
                "partial"
            } else if accepted {
                "accepted"
            } else {
                "rejected"
            });
            if !accepted {
                op.state = "failed".into();
                op.result["profileProjection"] = json!(if partial {
                    AWAITING_CONTACT_SYNC
                } else {
                    "not_applicable"
                });
                if partial {
                    op.result["code"] = json!("contact_privacy_partial");
                    if let ContactMutation::UpdatePrivacy { username, .. } = &attempt.action {
                        self.mark_partial_contact_privacy_pending(account, username, id)?;
                        self.store.append_event_once(
                            account,
                            &format!("contact-mutation-event:{id}"),
                            &crate::ContactUpdatedEvent {
                                action: Some("update_privacy".into()),
                                operation_id: Some(id.to_owned()),
                                ..crate::ContactUpdatedEvent::of(username)
                            },
                        )?;
                    }
                }
                op.updated_at = now();
                self.store.advance_contact_mutation(op, "failed", 0)?;
                return Ok(false);
            }
        } else {
            op.result["remoteOutcome"] = json!("not_applicable");
        }
        Ok(true)
    }
    /// Save what the accepted change makes known locally, and describe it in the
    /// operation's result.
    fn project_contact_mutation(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &mut Receipts,
        op: &mut Operation,
    ) -> Result<()> {
        if let ContactMutation::ClickOfficialAccountMenu {
            username,
            button_id,
            key,
        } = &attempt.action
        {
            op.result["accountId"] = json!(username);
            op.result["peerId"] = json!(username);
            op.result["buttonId"] = json!(button_id);
            op.result["key"] = json!(key);
            return Ok(());
        }
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, id)?;
        match &attempt.action {
            ContactMutation::SendRequest { message, .. } => {
                self.project_send_request(
                    account,
                    id,
                    attempt,
                    receipts,
                    message,
                    (&location, &keys, &options),
                    op,
                )?;
            }
            ContactMutation::DeleteRequest {
                id: request,
                expected_version,
            } => {
                wechat_profile::apply_contact_request_deletion(
                    &location,
                    &keys,
                    &request_username(request)?,
                    expected_version,
                    &options,
                )?;
                op.result["requestId"] = json!(request);
                op.result["scope"] = json!("local_history");
            }
            ContactMutation::AcceptRequest { id: request, .. } => {
                op.result["requestId"] = json!(request);
                op.result["relationship"] = json!(AWAITING_CONTACT_SYNC);
            }
            ContactMutation::RemoveContact { username } => {
                op.result["peerId"] = json!(username);
                op.result["changed"] = json!(attempt.rpc.is_some());
                op.result["relationship"] = json!(if attempt.rpc.is_some() {
                    AWAITING_CONTACT_SYNC
                } else {
                    "removed"
                });
            }
            ContactMutation::UpdatePrivacy {
                username, privacy, ..
            } => {
                op.result["peerId"] = json!(username);
                op.result["privacy"] = json!(privacy);
                op.result["changed"] = json!(attempt.rpc.is_some());
            }
            ContactMutation::CreateLabel { .. }
            | ContactMutation::RenameLabel { .. }
            | ContactMutation::DeleteLabel { .. }
            | ContactMutation::SetLabels { .. } => {
                self.project_label_mutation(account, attempt, receipts, op)?;
            }
            ContactMutation::SetContactFlag {
                username, flag, on, ..
            } => {
                op.result["peerId"] = json!(username);
                op.result["setting"] = json!(flag);
                op.result["on"] = json!(on);
                op.result["changed"] = json!(attempt.rpc.is_some());
                if is_clawbot_chat(username) {
                    let time = receipts.time.context(codes::CONTACT_RECEIPT_TIME_MISSING)?;
                    return self.project_clawbot_flag(account, id, username, *flag, *on, time);
                }
                // WeChat holds an ordinary star or block now, whether it
                // accepted the write or already had it: save it. A WeCom
                // contact's waits for sync.
                if !super::wecom::is_wecom(username) {
                    self.project_ordinary_mark(account, username, *flag, *on, id)?;
                }
            }
            ContactMutation::UpdateRemark {
                username, remark, ..
            } if super::wecom::is_wecom(username) => {
                // Linux writes nothing locally; the next sync brings the
                // remark with its pinyin.
                op.result["peerId"] = json!(username);
                op.result["remark"] = json!(remark);
                op.result["changed"] = json!(attempt.rpc.is_some());
            }
            ContactMutation::UpdateRemark {
                username, remark, ..
            } => {
                op.result["peerId"] = json!(username);
                op.result["remark"] = json!(remark);
                op.result["changed"] = json!(attempt.rpc.is_some());
                let saved = self
                    .profile_reader_owned(account)?
                    .contact(username)?
                    .remark;
                if attempt.rpc.is_some()
                    || saved.as_deref().unwrap_or("") != remark.as_deref().unwrap_or("")
                {
                    // WeChat versions remarks; an exact lookup saves its value,
                    // including when it already had the remark but the saved row
                    // is behind.
                    self.queue_remark_refresh(account, username, id)?;
                }
            }
            ContactMutation::UpdateDescription {
                username,
                description,
                ..
            } => self.project_description(account, username, description.as_deref(), id, op)?,
            ContactMutation::FollowOfficialAccount { .. } => {
                if op.result["accountId"].is_null() {
                    if let Some(peer) = attempt
                        .target
                        .as_ref()
                        .map(|t| t.username.as_str())
                        .filter(|u| !u.contains('@'))
                    {
                        op.result["accountId"] = json!(peer);
                        op.result["peerId"] = json!(peer);
                    }
                }
                op.result["changed"] = json!(attempt.rpc.is_some());
                op.result["relationship"] = json!(if attempt.rpc.is_some() {
                    AWAITING_CONTACT_SYNC
                } else {
                    "followed"
                });
            }
            ContactMutation::SetOfficialAccountStar { username, starred } => {
                op.result["peerId"] = json!(username);
                op.result["accountId"] = json!(username);
                op.result["starred"] = json!(starred);
                op.result["changed"] = json!(attempt.rpc.is_some());
                let applied = wechat_profile::apply_contact_flag_patch(
                    &location,
                    &keys,
                    username,
                    ContactFlag::Star.bit(),
                    *starred,
                    &options,
                )?;
                ensure!(applied.is_some(), codes::OFFICIAL_ACCOUNT_NOT_FOUND);
                self.invalidate_profile_reader(account);
            }
            ContactMutation::ClickOfficialAccountMenu { .. } => {}
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn project_send_request(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        receipts: &mut Receipts,
        message: &str,
        (location, keys, options): (
            &wechat_profile::ProfileLocation,
            &wechat_profile::KeyFile,
            &wechat_profile::WriteOptions,
        ),
        op: &mut Operation,
    ) -> Result<()> {
        if receipts.stage.is_none() {
            let target = attempt
                .target
                .as_ref()
                .context(codes::CONTACT_TARGET_MISSING)?;
            let reader = self.profile_reader_owned(account)?;
            let old = match reader.contact_request(&target.username) {
                Ok(r) => Some(r),
                Err(wechat_profile::ProfileError::NotCached) => None,
                Err(e) => return Err(e.into()),
            };
            let time = receipts.time.context(codes::CONTACT_RECEIPT_TIME_MISSING)?;
            let input = ContactRequestProjection {
                username: target.username.clone(),
                encrypted_username: target.username.clone(),
                message_type: 37,
                message: ContactRequestMessage {
                    server_id: "0".into(),
                    content: message.to_owned(),
                    timestamp: time,
                    sender: true,
                },
                ticket: String::new(),
                scene: target.scene,
                attention: true,
                waiting: true,
                aged: wechat_store::unix_seconds().saturating_sub(time) > 259200,
            };
            receipts.stage = Some(wechat_profile::stage_contact_request_projection(
                old.as_ref(),
                &input,
            )?);
            self.store.update_contact_receipts(
                account,
                id,
                &self.vault.seal(
                    account,
                    &purpose(id, "receipts"),
                    &serde_json::to_vec(receipts)?,
                )?,
            )?;
        }
        wechat_profile::apply_contact_request_projection(
            location,
            keys,
            receipts.stage.as_ref().unwrap(),
            options,
        )?;
        op.result["requestId"] = json!(request_id(&attempt.target.as_ref().unwrap().username));
        Ok(())
    }
    /// Sync can finish while the network permit is released. Reconcile the
    /// canonical row after publishing the waiting operation as well, then
    /// announce the change.
    pub(super) fn reconcile_contact_mutation(
        &self,
        account: &str,
        id: &str,
        attempt: &Attempt,
        op: &Operation,
    ) -> Result<()> {
        let target = match &attempt.action {
            ContactMutation::AcceptRequest { .. } => {
                attempt.target.as_ref().map(|t| t.username.as_str())
            }
            ContactMutation::SendRequest { .. }
                if op.result["profileProjection"] == AWAITING_CONTACT_SYNC =>
            {
                attempt.target.as_ref().map(|t| t.username.as_str())
            }
            ContactMutation::RemoveContact { username } => Some(username.as_str()),
            ContactMutation::UpdatePrivacy { username, .. } if attempt.rpc.is_some() => {
                Some(username.as_str())
            }
            ContactMutation::FollowOfficialAccount { .. } if attempt.rpc.is_some() => op.result
                ["accountId"]
                .as_str()
                .or_else(|| attempt.target.as_ref().map(|t| t.username.as_str())),
            _ => None,
        };
        if let Some(target) = target {
            let contact = self
                .profile_reader_owned(account)?
                .contact_for_request(target)?;
            if contact.is_none()
                && is_wecom(target)
                && matches!(attempt.action, ContactMutation::RemoveContact { .. })
            {
                // Command 402 deletes a WeCom row: a missing row is the removal.
                self.settle_contact_relationship(account, target, false, id)?;
            }
            if let Some(contact) = contact {
                let member = flag(&contact);
                if member
                    == matches!(
                        attempt.action,
                        ContactMutation::AcceptRequest { .. }
                            | ContactMutation::SendRequest { .. }
                            | ContactMutation::UpdatePrivacy { .. }
                            | ContactMutation::FollowOfficialAccount { .. }
                    )
                {
                    self.settle_contact_relationship(account, &contact.username, member, id)?;
                }
            }
        }
        if let Some(username) = super::wecom_edits::wecom_edit_target(&attempt.action) {
            if attempt.rpc.is_some() {
                self.settle_saved_wecom_edits(account, username)?;
            }
        }
        let key = format!("contact-mutation-event:{id}");
        let text = |field: &str| op.result[field].as_str().map(str::to_owned);
        let (action, operation_id) = (Some(attempt.action.name().to_owned()), Some(id.to_owned()));
        match attempt.action {
            ContactMutation::UpdatePrivacy { .. }
            | ContactMutation::UpdateRemark { .. }
            | ContactMutation::UpdateDescription { .. }
            | ContactMutation::SetContactFlag { .. }
            | ContactMutation::SetLabels { .. }
            | ContactMutation::FollowOfficialAccount { .. }
            | ContactMutation::SetOfficialAccountStar { .. } => {
                let event = crate::ContactUpdatedEvent {
                    action,
                    contact_id: text("peerId"),
                    operation_id,
                    request_id: Some(text("requestId")),
                    ..crate::ContactUpdatedEvent::of("")
                };
                self.store.append_event_once(account, &key, &event)?;
            }
            // Saving the fetched label list announces `contacts.labels.updated`;
            // Official Account menu clicks announce completion via `operation.updated`.
            ContactMutation::CreateLabel { .. }
            | ContactMutation::RenameLabel { .. }
            | ContactMutation::DeleteLabel { .. }
            | ContactMutation::ClickOfficialAccountMenu { .. } => {}
            ContactMutation::SendRequest { .. }
            | ContactMutation::AcceptRequest { .. }
            | ContactMutation::DeleteRequest { .. }
            | ContactMutation::RemoveContact { .. } => {
                let event = crate::FriendRequestUpdatedEvent {
                    action,
                    contact_id: Some(text("peerId")),
                    operation_id,
                    request_id: text("requestId"),
                    source: None,
                };
                self.store.append_event_once(account, &key, &event)?;
            }
        }
        Ok(())
    }
    pub(crate) fn settle_contact_relationship(
        &self,
        account: &str,
        username: &str,
        member: bool,
        receipt: &str,
    ) -> Result<()> {
        let current = if member {
            self.profile_reader_owned(account)?.contact(username).ok()
        } else {
            None
        };
        let saved_privacy = if self.contact_privacy_resolved(account, username)? {
            current
                .as_ref()
                .and_then(|contact| canonical_privacy(account, username, contact).ok())
                .map(|snapshot| snapshot.privacy)
        } else {
            None
        };
        if member {
            let reader = self.profile_reader_owned(account)?;
            let alias = current
                .as_ref()
                .and_then(|c| match c.raw_fields.get("encrypt_username") {
                    Some(wechat_profile::SqlValue::Text(v)) if !v.is_empty() => Some(v.clone()),
                    _ => None,
                });
            for identity in std::iter::once(username).chain(alias.as_deref()) {
                if let Ok(row) = reader.contact_request(identity) {
                    if row.attention == Some(true) {
                        let key = format!(
                            "friend-attention-stage:{receipt}:{}",
                            digest(row.username.as_bytes())
                        );
                        let stage = if let Some(raw) = self.store.runtime(account, &key)? {
                            serde_json::from_slice(&self.vault.open_record(account, &key, &raw)?)?
                        } else {
                            let stage = wechat_profile::stage_contact_request_attention(&row)?;
                            self.store.put_runtime(
                                account,
                                &key,
                                &self
                                    .vault
                                    .seal(account, &key, &serde_json::to_vec(&stage)?)?,
                            )?;
                            stage
                        };
                        let (location, keys) = self.profile_location_keys(account)?;
                        wechat_profile::apply_contact_request_projection(
                            &location,
                            &keys,
                            &stage,
                            &self.write_options(account, receipt)?,
                        )?;
                        self.store.append_event_once(
                            account,
                            &format!(
                                "friend-attention:{receipt}:{}",
                                digest(row.username.as_bytes())
                            ),
                            &crate::FriendRequestUpdatedEvent {
                                action: None,
                                contact_id: None,
                                operation_id: None,
                                request_id: Some(request_id(&row.username)),
                                source: Some("contact_sync".into()),
                            },
                        )?;
                    }
                }
            }
        }
        for record in self.store.pending_contact_relationships(account)? {
            if record.operation.state != "succeeded" {
                continue;
            }
            let (a, _) = self.load_contact_attempt(&record)?;
            // WeCom privacy isn't read back from the contact row, so a WeCom
            // accept, or a WeCom request that added the person, settles once
            // they are a saved contact.
            let wecom = a.target.as_ref().is_some_and(|t| is_wecom(&t.username));
            let matches = match &a.action {
                ContactMutation::SendRequest { .. } => {
                    member
                        && a.wecom.is_some()
                        && a.target.as_ref().is_some_and(|t| t.username == username)
                }
                ContactMutation::AcceptRequest { privacy, .. } => {
                    member
                        && (wecom || privacy.is_none_or(|wanted| saved_privacy == Some(wanted)))
                        && a.target.as_ref().is_some_and(|t| {
                            t.username == username
                                || self
                                    .profile_reader_owned(account)
                                    .and_then(|r| Ok(r.contact_for_request(&t.username)?))
                                    .ok()
                                    .flatten()
                                    .is_some_and(|c| c.username == username)
                        })
                }
                ContactMutation::RemoveContact { username: peer } => !member && peer == username,
                ContactMutation::UpdatePrivacy {
                    username: peer,
                    privacy,
                    ..
                } => member && peer == username && saved_privacy == Some(*privacy),
                ContactMutation::FollowOfficialAccount { .. } => {
                    let expected_peer = record.operation.result["accountId"]
                        .as_str()
                        .or_else(|| a.target.as_ref().map(|t| t.username.as_str()));
                    member
                        && expected_peer.is_some_and(|peer| {
                            peer == username
                                || self
                                    .profile_reader_owned(account)
                                    .and_then(|r| Ok(r.contact_for_request(peer)?))
                                    .ok()
                                    .flatten()
                                    .is_some_and(|c| c.username == username)
                        })
                }
                _ => false,
            };
            if matches {
                // Finish at the step the operation reached: a WeCom card
                // request ends at step 1 (lookup, then add), and the store
                // refuses to move a step backwards.
                let step = record.step;
                let mut op = record.operation;
                op.result["profileProjection"] = json!("complete");
                op.result["relationship"] = json!(if matches!(
                    a.action,
                    ContactMutation::FollowOfficialAccount { .. }
                ) {
                    "followed"
                } else if member {
                    "contact"
                } else {
                    "removed"
                });
                if matches!(a.action, ContactMutation::FollowOfficialAccount { .. })
                    && op.result["accountId"].is_null()
                {
                    op.result["accountId"] = json!(username);
                    op.result["peerId"] = json!(username);
                }
                op.updated_at = now();
                self.store
                    .advance_contact_mutation(&op, "succeeded", step)?;
            }
        }
        Ok(())
    }

    pub(in crate::runtime) fn settle_partial_contact_privacy(
        &self,
        account: &str,
        username: &str,
    ) -> Result<()> {
        for record in self.partial_contact_privacy(account, username)? {
            let mut op = record.operation;
            op.result["profileProjection"] = json!("complete");
            op.updated_at = now();
            self.store
                .advance_contact_mutation(&op, "failed", record.step)?;
        }
        Ok(())
    }

    /// Whether a privacy change for `username` that WeChat applied in part
    /// still waits for a contact record to show its outcome.
    pub(in crate::runtime) fn partial_contact_privacy_waiting(
        &self,
        account: &str,
        username: &str,
    ) -> Result<bool> {
        Ok(self
            .partial_contact_privacy(account, username)?
            .iter()
            .any(|record| record.operation.result["profileProjection"] == AWAITING_CONTACT_SYNC))
    }

    /// Privacy changes for `username` that WeChat applied in part: failed
    /// operations whose outcome a later contact record shows.
    fn partial_contact_privacy(
        &self,
        account: &str,
        username: &str,
    ) -> Result<Vec<wechat_store::StoredContactMutation>> {
        let mut out = Vec::new();
        for record in self.store.pending_contact_relationships(account)? {
            if record.operation.state != "failed" || record.operation.result["partial"] != true {
                continue;
            }
            let (attempt, _) = self.load_contact_attempt(&record)?;
            if matches!(&attempt.action, ContactMutation::UpdatePrivacy { username: peer, .. } if peer == username)
            {
                out.push(record);
            }
        }
        Ok(out)
    }

    pub(in crate::runtime) fn repair_contact_mutations(&self, account: &str) -> Result<()> {
        for record in self.store.projecting_contact_mutations(account)? {
            let (a, mut r) = self.load_contact_attempt(&record)?;
            if a.rpc.is_none() || r.reply.is_some() || r.reused_label.is_some() {
                let _ = self.finish_contact(account, &record.operation.id, &a, &mut r);
            }
        }
        Ok(())
    }

    /// Prepare an accept or local-history delete against an inspected request version.
    pub(super) fn request_row_mutation_rpc(
        &self,
        account: &str,
        action: &ContactMutation,
        id: &str,
        expected_version: &str,
        state: &AccountState,
    ) -> Result<(Option<ContactRpc>, Option<ContactRequestTarget>)> {
        let row = self
            .profile_reader_owned(account)?
            .contact_request(&request_username(id)?)?;
        ensure!(
            row.version == expected_version,
            codes::STALE_CONTACT_REQUEST
        );
        if matches!(action, ContactMutation::AcceptRequest { .. }) {
            let privacy = match action {
                ContactMutation::AcceptRequest { privacy, .. } => *privacy,
                _ => None,
            };
            if privacy.is_some() {
                self.ensure_no_pending_contact_privacy(account, &row.username)?;
                self.ensure_no_active_contact_privacy(account, &row.username, None)?;
            }
            ensure!(
                self.request_view(account, &row)?["actionable"] == true,
                codes::CONTACT_REQUEST_NOT_ACTIONABLE
            );
            let target = ContactRequestTarget {
                username: row.username,
                ticket: row.ticket,
                scene: row.scene,
            };
            let rpc = if super::wecom::is_wecom(&target.username) {
                super::wecom::wecom_accept_rpc(&target, privacy.as_ref())?
            } else {
                wechat_protocol::accept_contact_request_rpc(
                    state,
                    &AcceptContactRequest {
                        target: target.clone(),
                        privacy,
                    },
                )?
            };
            Ok((Some(rpc), Some(target)))
        } else {
            Ok((None, None))
        }
    }
}
