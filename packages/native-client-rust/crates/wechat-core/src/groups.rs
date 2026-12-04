//! One-attempt group mutations. Repair only consumes sealed replies; it never
//! submits a mutation, fetches metadata or starts an upload.
use super::*;
use anyhow::ensure;
use wechat_error::codes;
use wechat_profile::{
    ContactProjection, GroupProjection, NativeFieldPatch, NativeGroupEdit, NativeMemberPatch,
    NativeRosterPatch, RawFields, SqlValue,
};
use wechat_protocol::protobuf as p;
use wechat_protocol::{
    decode_group_mutation, group_mutation_requests, observed_created_group, GroupMutationReply,
    GroupRpc,
};
use wechat_store::StoredGroupMutation;

#[derive(Serialize, Deserialize)]
struct Attempt {
    action: GroupMutation,
    requests: Vec<GroupRpc>,
    own: String,
    uin: u32,
    generation: String,
    owner: String,
    epoch: Option<Vec<u8>>,
    #[serde(default)]
    profile_revision: Option<Vec<u8>>,
    #[serde(default)]
    pin_clear_folded_primary: bool,
}
#[derive(Default, Serialize, Deserialize)]
struct Receipts {
    replies: Vec<Vec<u8>>,
    #[serde(default)]
    pin_projection_time: Option<u32>,
}
fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}
fn purpose(id: &str, kind: &str) -> String {
    format!("group-mutation:{id}:{kind}")
}
fn requested(action: &GroupMutation) -> &[String] {
    match action {
        GroupMutation::Create { members, .. }
        | GroupMutation::AddMembers { members, .. }
        | GroupMutation::RemoveMembers { members, .. } => members,
        _ => &[],
    }
}
fn action_name(action: &GroupMutation) -> &'static str {
    match action {
        GroupMutation::Create { .. } => "create",
        GroupMutation::Rename { .. } => "rename",
        GroupMutation::Leave { .. } => "leave",
        GroupMutation::AddMembers { .. } => "add_members",
        GroupMutation::RemoveMembers { .. } => "remove_members",
        GroupMutation::MyName { .. } => "my_name",
        GroupMutation::ClearAnnouncement { .. } => "clear_announcement",
        GroupMutation::Mute { .. } => "mute",
        GroupMutation::Pin { .. } => "pin",
    }
}
fn integer(fields: &RawFields, name: &str) -> Option<i64> {
    match fields.get(name) {
        Some(SqlValue::Integer(n)) => n.parse().ok(),
        _ => None,
    }
}

fn contact_not_deleted(fields: &RawFields) -> bool {
    matches!(fields.get("delete_flag"), Some(SqlValue::Null))
        || integer(fields, "delete_flag") == Some(0)
}

impl Core {
    pub(super) fn group_revision(&self, account: &str, group: &str) -> Result<Option<Vec<u8>>> {
        self.store.runtime(
            account,
            &format!("group-revision:{:x}", Sha256::digest(group.as_bytes())),
        )
    }
    pub(super) fn mark_group_revision(
        &self,
        account: &str,
        group: &str,
        revision: &str,
    ) -> Result<()> {
        self.store.put_runtime(
            account,
            &format!("group-revision:{:x}", Sha256::digest(group.as_bytes())),
            revision.as_bytes(),
        )
    }
    pub(crate) fn group_info(&self, account: &str, id: &str) -> Result<Value> {
        let mut value = self.catalog_item(account, "groups", id)?;
        let contact = self.group_contact(account, id)?;
        let flag = integer(&contact.raw_fields, "flag");
        value["name"] = json!(contact.nickname);
        value["remark"] = json!(contact.remark);
        value["muted"] = json!(integer(&contact.raw_fields, "chat_room_notify").and_then(
            |n| match n {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            }
        ));
        value["minimized"] = json!(flag.map(|f| f & 0x10000000 != 0));
        value["isInGroup"] = json!(
            integer(&contact.raw_fields, "is_in_chat_room").and_then(|n| match n {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            })
        );
        value["source"] = json!("cached");
        value["rosterCoverage"] = json!("partial");
        let own = self.profile_username(account)?;
        let permissions = self
            .profile_reader_owned(account)?
            .group_mention_permissions(id, own.as_deref())?;
        value["administratorIds"] = json!(permissions.administrator_ids);
        value["canMentionAll"] = json!(permissions.can_mention_all);
        if let Some(own) = own {
            let member = self.group_member(account, id, &own)?;
            value["myDisplayName"] = member["member"]["roomDisplayName"].clone();
        }
        Ok(value)
    }
    fn group_contact(&self, account: &str, id: &str) -> Result<wechat_profile::Contact> {
        match self.profile_reader_owned(account)?.contact(id) {
            Ok(contact) => Ok(contact),
            Err(wechat_profile::ProfileError::NotCached) => bail!(codes::GROUP_CONTACT_UNAVAILABLE),
            Err(error) => Err(error.into()),
        }
    }
    fn load_group_attempt(&self, record: &StoredGroupMutation) -> Result<(Attempt, Receipts)> {
        let op = &record.operation;
        let attempt: Attempt = serde_json::from_slice(&self.vault.open_record(
            &op.account_id,
            &purpose(&op.id, "request"),
            &record.encrypted_request,
        )?)?;
        let receipts: Receipts = serde_json::from_slice(&self.vault.open_record(
            &op.account_id,
            &purpose(&op.id, "receipts"),
            &record.encrypted_receipts,
        )?)?;
        attempt.action.validate(&attempt.own)?;
        ensure!(
            op.kind == "group_mutation"
                && op.result["action"] == action_name(&attempt.action)
                && receipts.replies.len() <= attempt.requests.len()
                && attempt.requests.len() <= 3,
            codes::GROUP_OPERATION_IDENTITY_CONFLICT
        );
        Ok((attempt, receipts))
    }
    /// The account actor covers admission, current contact state and the worker.
    pub(crate) async fn mutate_group(
        self: &Arc<Self>,
        account: &str,
        action: GroupMutation,
        key: &str,
    ) -> Result<Operation> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        let operation_guard = self.lock_operation(account, "group_recall").await?;
        let (op, created, guard) = self.admit_group_guarded(account, action, key).await?;
        if created {
            let worker_account = account.to_owned();
            let core = self.clone();
            let id = op.id.clone();
            tokio::spawn(async move {
                let result: Result<()> = async {
                    let worker = core.clone();
                    let account = worker_account.clone();
                    let operation = id.clone();
                    blocking(move || {
                        let _operation = operation_guard;
                        let mut permit = crate::account_network::AccountNetworkPermit {
                            guard: Some(guard),
                            runtime: tokio::runtime::Handle::current(),
                        };
                        worker.execute_group(&account, &operation, |state, rpc| {
                            permit.transfer(&worker, &account, || {
                                worker
                                    .account_upstream(&account)?
                                    .group_mutation_raw(state, rpc)
                            })
                        })?;
                        Ok(())
                    })
                    .await
                }
                .await;
                if result.is_err() {
                    if let Ok(guard) = core.lock_account(&worker_account).await {
                        let _ = blocking(move || {
                            let _guard = guard;
                            core.hold_group(&worker_account, &id)?;
                            Ok(())
                        })
                        .await;
                    }
                }
            });
        }
        Ok(op)
    }
    async fn admit_group_guarded(
        self: &Arc<Self>,
        account: &str,
        action: GroupMutation,
        key: &str,
    ) -> Result<(Operation, bool, tokio::sync::OwnedMutexGuard<()>)> {
        let account = account.to_owned();
        let key = key.to_owned();
        let core = self.clone();
        let guard = self.lock_account(&account).await?;
        blocking(move || {
            let (operation, created) = core.admit_group(&account, action, &key)?;
            // Carry ownership into the worker instead of leaving a heartbeat-sized
            // gap between admission and the operation's credential-generation check.
            Ok((operation, created, guard))
        })
        .await
    }
    #[expect(clippy::too_many_lines)]
    fn admit_group(
        &self,
        account: &str,
        action: GroupMutation,
        key: &str,
    ) -> Result<(Operation, bool)> {
        let hash = digest(&serde_json::to_vec(&action)?);
        if let Some(prior) = self
            .store
            .group_mutation_by_key(account, key, Some(&hash))?
        {
            return Ok((prior.operation, false));
        }
        let mut state = self.account_state(account)?;
        action.validate(&state.own_username)?;
        let mut minimized = false;
        if let Some(target) = action.target() {
            let contact = self.group_contact(account, target)?;
            if matches!(
                action,
                GroupMutation::Mute { .. } | GroupMutation::Pin { .. }
            ) && !target.ends_with("@chatroom")
            {
                ensure!(
                    !contact.is_group
                        && contact.local_type == Some(1)
                        && contact_not_deleted(&contact.raw_fields)
                        && integer(&contact.raw_fields, "flag").is_some_and(|flag| u32::try_from(
                            flag
                        )
                        .is_ok()
                            && flag & 1 != 0),
                    codes::ORDINARY_CONTACT_REQUIRED
                );
            } else {
                ensure!(
                    contact.is_group
                        && contact.local_type == Some(2)
                        && contact_not_deleted(&contact.raw_fields)
                        && integer(&contact.raw_fields, "is_in_chat_room") == Some(1),
                    codes::ORDINARY_GROUP_REQUIRED
                );
                let flag =
                    integer(&contact.raw_fields, "flag").context(codes::GROUP_STATE_INCOMPLETE)?;
                minimized = flag & 0x10000000 != 0;
            }
            if matches!(action, GroupMutation::Pin { .. }) {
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
        }
        if matches!(
            action,
            GroupMutation::Create { .. } | GroupMutation::AddMembers { .. }
        ) {
            for member in requested(&action) {
                let contact = self.group_contact(account, member)?;
                ensure!(
                    !contact.is_group
                        && contact.local_type == Some(1)
                        && integer(&contact.raw_fields, "flag").is_some_and(|f| f & 1 != 0)
                        && contact_not_deleted(&contact.raw_fields),
                    codes::ORDINARY_CONTACT_REQUIRED
                );
            }
        }
        let mut pin_clear_folded_primary = false;
        let requests = if let GroupMutation::Pin { thread_id, pinned } = &action {
            let reply = self.metadata_contact_reply(account, std::slice::from_ref(thread_id))?;
            ensure!(
                reply.value.contacts.len() == 1
                    && reply.value.results.iter().all(|result| *result == 0),
                codes::CONTACT_SNAPSHOT_UNAVAILABLE
            );
            let record = &reply.value.contacts[0];
            let requests = wechat_protocol::contact_pinning_requests(record, *pinned)
                .context(codes::THREAD_PINNING_UNAVAILABLE)?;
            let fields = wechat_protocol::protobuf::decode(&record.raw)?;
            pin_clear_folded_primary = *pinned
                && if thread_id.ends_with("@chatroom") {
                    wechat_protocol::protobuf::scalar(&fields, 8)? & 0x10000000 != 0
                } else {
                    wechat_protocol::protobuf::scalar(&fields, 83)? & 0x80 != 0
                };
            state = self.account_state(account)?;
            requests
        } else if let GroupMutation::Mute { thread_id, muted } = &action {
            if !thread_id.ends_with("@chatroom") {
                let reply =
                    self.metadata_contact_reply(account, std::slice::from_ref(thread_id))?;
                ensure!(
                    reply.value.contacts.len() == 1
                        && reply.value.results.iter().all(|result| *result == 0),
                    codes::CONTACT_SNAPSHOT_UNAVAILABLE
                );
                let request = wechat_protocol::contact_notification_request(
                    &reply.value.contacts[0],
                    *muted,
                )?;
                state = self.account_state(account)?;
                vec![request]
            } else {
                group_mutation_requests(&state, &action, minimized)?
            }
        } else {
            group_mutation_requests(&state, &action, minimized)?
        };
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
        let mut result = json!({"action":action_name(&action),"targetId":action.target(),"groupId":action.target(),"remoteOutcome":"not_attempted","steps":[],"members":[],"unconfirmedMembers":requested(&action),"profileProjection":"pending","retryable":false});
        result["projectionGaps"] = json!([
            "local_notices_and_search_indexes_not_reconstructed",
            "unreturned_member_state_unconfirmed"
        ]);
        // Thread notification operations share the guarded one-attempt journal.
        if let GroupMutation::Mute { thread_id, .. } | GroupMutation::Pin { thread_id, .. } =
            &action
        {
            result["threadId"] = json!(thread_id);
            if !thread_id.ends_with("@chatroom") {
                result["groupId"] = Value::Null;
            }
        }
        if let GroupMutation::Pin { pinned, .. } = &action {
            result["pinned"] = json!(pinned);
            result["projectionGaps"] = json!([]);
            result["crossDatabaseAtomic"] = json!(false);
        }
        let stamp = now();
        let op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: "group_mutation".into(),
            state: "queued".into(),
            result,
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let profile_revision = action
            .target()
            .map(|target| self.group_revision(account, target))
            .transpose()?
            .flatten();
        let attempt = Attempt {
            action,
            requests,
            own: state.own_username.clone(),
            uin: state.uin,
            generation: digest(&cipher),
            owner: self.ownership_generation.clone(),
            epoch,
            profile_revision,
            pin_clear_folded_primary,
        };
        self.store.create_group_mutation(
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
    #[expect(clippy::too_many_lines)]
    fn execute_group<F>(&self, account: &str, id: &str, mut remote: F) -> Result<Operation>
    where
        F: FnMut(&mut AccountState, &GroupRpc) -> Result<Vec<u8>>,
    {
        let record = self.store.group_mutation(account, id)?;
        if record.phase != "queued" {
            return Ok(record.operation);
        }
        let (attempt, mut receipts) = self.load_group_attempt(&record)?;
        let mut op = record.operation;
        let preflight = (|| -> Result<(AccountState, Vec<u8>)> {
            let state = self.account_state(account)?;
            let cipher = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            ensure!(
                attempt.owner == self.ownership_generation
                    && digest(&cipher) == attempt.generation
                    && state.own_username == attempt.own
                    && state.uin == attempt.uin,
                codes::AUTHORIZATION_GENERATION_CHANGED
            );
            Ok((state, cipher))
        })();
        let (mut state, mut expected) = match preflight {
            Ok(value) => value,
            Err(_) => {
                op.state = "failed".into();
                op.result["code"] = json!("group_preflight_failed");
                op.updated_at = now();
                self.store.advance_group_mutation(&op, "failed", 0)?;
                return Ok(op);
            }
        };
        let fence = self.session_fence(account)?;
        let desired = self.store.runtime(account, "desired")?;
        for (step, rpc) in attempt.requests.iter().enumerate() {
            if self.stopping.load(Ordering::Acquire) {
                return self.hold_group(account, id);
            }
            match self.store.begin_group_step(
                account,
                id,
                step,
                &expected,
                attempt.epoch.as_deref(),
                &attempt.owner,
            ) {
                Ok(true) => {}
                Ok(false) => return Ok(self.store.group_mutation(account, id)?.operation),
                Err(_) => return self.hold_group(account, id),
            }
            let raw = match remote(&mut state, rpc) {
                Ok(raw) => raw,
                Err(_) => return self.hold_group(account, id),
            };
            receipts.replies.push(raw);
            if matches!(attempt.action, GroupMutation::Pin { .. }) && rpc.opcode == Some(2) {
                receipts.pin_projection_time = Some(u32::try_from(wechat_store::unix_seconds())?);
            }
            self.store.receive_group_step(
                account,
                id,
                step,
                &self.vault.seal(
                    account,
                    &purpose(id, "receipts"),
                    &serde_json::to_vec(&receipts)?,
                )?,
            )?;
            let raw = &receipts.replies[step];
            if rpc.cgi == 119 {
                if let Some(group) = observed_created_group(raw) {
                    op.result["groupId"] = json!(group);
                }
            }
            let reply = match decode_group_mutation(rpc, raw, requested(&attempt.action)) {
                Ok(reply) if !reply.uncertain => reply,
                _ => {
                    return self.finish_group_review(
                        op,
                        &attempt,
                        &receipts,
                        step,
                        "group_reply_unverified",
                    )
                }
            };
            self.summarize_group_reply(&mut op, rpc, &reply);
            if matches!(rpc.cgi, 119 | 120 | 179) {
                op.result["unconfirmedMembers"] = json!(requested(&attempt.action)
                    .iter()
                    .filter(|name| !reply.members.iter().any(|m| &m.username == *name))
                    .collect::<Vec<_>>());
                op.result["memberOutcome"] = json!(if reply.members.len()
                    == requested(&attempt.action).len()
                    && reply
                        .members
                        .iter()
                        .all(|m| rpc.cgi == 179 || m.status == Some(0))
                {
                    "accepted"
                } else {
                    "partial"
                });
            }
            let saved = (|| -> Result<Vec<u8>> {
                self.save_network_state(account, &state, &expected, &fence, desired.as_deref())?;
                self.store
                    .runtime(account, "account-state")?
                    .context(codes::AUTH_REQUIRED)
            })();
            let saved = match saved {
                Ok(saved) => saved,
                Err(_) => {
                    return self.finish_group_review(
                        op,
                        &attempt,
                        &receipts,
                        step,
                        "authorization_generation_changed",
                    )
                }
            };
            expected = saved;
            // A known DelContact/DelChatContact rejection does not negate Quit.
            let cleanup = matches!(attempt.action, GroupMutation::Leave { .. }) && step < 2;
            let keep_going = (reply.accepted || cleanup) && step + 1 < attempt.requests.len();
            let projected = self
                .project_group_receipts(&op, &attempt, &receipts)
                .is_ok();
            op.result["profileProjection"] = json!(if projected
                && matches!(attempt.action, GroupMutation::Pin { .. })
                && reply.accepted
                && !keep_going
            {
                "complete"
            } else if projected {
                "partial"
            } else {
                "pending"
            });
            op.updated_at = now();
            if keep_going {
                op.state = "running".into();
                self.store.advance_group_mutation(&op, "queued", step + 1)?;
                continue;
            }
            op.result["remoteOutcome"] = json!(if reply.accepted {
                "accepted"
            } else {
                "rejected"
            });
            op.state = if reply.accepted {
                "succeeded"
            } else {
                "failed"
            }
            .into();
            if reply.accepted {
                self.store.advance_group_mutation(&op, "projecting", step)?;
                self.store.advance_group_mutation(&op, "succeeded", step)?;
            } else {
                self.store.advance_group_mutation(&op, "failed", step)?;
            }
            return Ok(op);
        }
        bail!(codes::INVALID_GROUP_OPERATION)
    }
    fn summarize_group_reply(
        &self,
        op: &mut Operation,
        rpc: &GroupRpc,
        reply: &GroupMutationReply,
    ) {
        op.result["steps"].as_array_mut().expect("group steps").push(json!({"cgi":rpc.cgi,"opcode":rpc.opcode,"serviceCode":reply.service_code,"commandResults":reply.command_results,"accepted":reply.accepted}));
        if let Some(group) = &reply.group_id {
            op.result["groupId"] = json!(group);
        }
        if !reply.members.is_empty() || matches!(rpc.cgi, 119 | 120 | 179) {
            op.result["members"] = json!(reply.members);
            op.result["declaredMemberCount"] = json!(reply.declared_count);
        }
    }
    fn finish_group_review(
        &self,
        mut op: Operation,
        attempt: &Attempt,
        receipts: &Receipts,
        step: usize,
        code: &str,
    ) -> Result<Operation> {
        op.state = "needs_review".into();
        op.updated_at = now();
        op.result["remoteOutcome"] = json!("unknown");
        op.result["code"] = json!(code);
        if self.project_group_receipts(&op, attempt, receipts).is_ok() {
            op.result["profileProjection"] = json!("partial");
        }
        self.store
            .advance_group_mutation(&op, "needs_review", step)?;
        Ok(op)
    }
    fn hold_group(&self, account: &str, id: &str) -> Result<Operation> {
        let record = self.store.group_mutation(account, id)?;
        if !matches!(record.phase.as_str(), "queued" | "submitting" | "received") {
            return Ok(record.operation);
        }
        let (attempt, receipts) = self.load_group_attempt(&record)?;
        self.finish_group_review(
            record.operation,
            &attempt,
            &receipts,
            record.step,
            "group_outcome_unknown",
        )
    }
    #[expect(clippy::too_many_lines)]
    fn project_group_receipts(
        &self,
        op: &Operation,
        attempt: &Attempt,
        receipts: &Receipts,
    ) -> Result<()> {
        let account = &op.account_id;
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, &op.id)?;
        let target = op.result["groupId"].as_str().or(attempt.action.target());
        if let Some(target) = target {
            let current = self.group_revision(account, target)?;
            ensure!(
                current == attempt.profile_revision || current.as_deref() == Some(op.id.as_bytes()),
                codes::GROUP_PROJECTION_SUPERSEDED
            );
        }
        let mut changed = false;
        for (rpc, raw) in attempt.requests.iter().zip(&receipts.replies) {
            let reply = decode_group_mutation(rpc, raw, requested(&attempt.action))?;
            if !reply.accepted {
                continue;
            }
            let group = reply
                .group_id
                .as_deref()
                .or(attempt.action.target())
                .context(codes::GROUP_REPLY_IDENTITY_MISSING)?;
            if let GroupMutation::Pin { thread_id, pinned } = &attempt.action {
                if rpc.opcode == Some(74) {
                    wechat_profile::apply_native_group_edit(
                        &location,
                        &keys,
                        thread_id,
                        NativeGroupEdit::Unfold {
                            own: attempt.own.clone(),
                        },
                        &options,
                    )?;
                } else if rpc.opcode == Some(2) {
                    ensure!(
                        wechat_profile::apply_contact_pin_patch(
                            &location,
                            &keys,
                            thread_id,
                            *pinned,
                            attempt.pin_clear_folded_primary,
                            receipts
                                .pin_projection_time
                                .context(codes::PIN_PROJECTION_TIMESTAMP_MISSING)?,
                            &options
                        )?
                        .is_some(),
                        codes::CONTACT_STATE_INCOMPLETE
                    );
                    // Oplog2 accepted the complete primary flag baseline from
                    // the refreshed contact, including unrelated preferences.
                    // Match that accepted record rather than restoring stale
                    // bits from the pre-refresh local cache.
                    let outer = p::decode(&rpc.body)?;
                    let list = p::decode(p::data(&outer, 1)?)?;
                    let item = p::decode(p::data(&list, 2)?)?;
                    ensure!(p::scalar(&item, 1)? == 2, codes::INVALID_PIN_RECEIPT);
                    let contact = p::decode(&p::unbuffer(p::data(&item, 2)?)?)?;
                    let flag = u32::try_from(p::scalar(&contact, 8)?)?;
                    wechat_profile::apply_contact_patch(
                        &location,
                        &keys,
                        &ContactProjection {
                            username: thread_id.clone(),
                            fields: [("flag".into(), SqlValue::Integer(flag.to_string()))]
                                .into_iter()
                                .collect(),
                        },
                        &options,
                    )?;
                    self.store.clear_runtime(
                        account,
                        &format!("contact-pinning-unresolved:{thread_id}"),
                    )?;
                } else {
                    bail!(codes::INVALID_PIN_RECEIPT);
                }
                changed = true;
                continue;
            }
            if let GroupMutation::Mute { thread_id, muted } = &attempt.action {
                if !thread_id.ends_with("@chatroom") {
                    ensure!(
                        wechat_profile::apply_contact_mute_patch(
                            &location, &keys, thread_id, *muted, &options
                        )?
                        .is_some(),
                        codes::CONTACT_STATE_INCOMPLETE
                    );
                    self.store.clear_runtime(
                        account,
                        &format!("contact-notifications-unresolved:{thread_id}"),
                    )?;
                    changed = true;
                    continue;
                }
            }
            if rpc.cgi == 119 {
                let mut contact = RawFields::new();
                for (name, value) in [
                    ("nick_name", &reply.name),
                    ("pin_yin_initial", &reply.name_initials),
                    ("quan_pin", &reply.name_pinyin),
                ] {
                    contact.insert(
                        name.into(),
                        SqlValue::Text(value.clone().context(codes::INCOMPLETE_GROUP_REPLY)?),
                    );
                }
                for (name, value) in [
                    ("local_type", 2),
                    ("flag", 2),
                    ("delete_flag", 0),
                    ("is_in_chat_room", 1),
                    ("chat_room_notify", 1),
                ] {
                    contact.insert(name.into(), SqlValue::Integer(value.to_string()));
                }
                wechat_profile::apply_contact_patch(
                    &location,
                    &keys,
                    &ContactProjection {
                        username: group.into(),
                        fields: contact,
                    },
                    &options,
                )?;
                let mut group_fields = RawFields::new();
                group_fields.insert("owner".into(), SqlValue::Text(attempt.own.clone()));
                wechat_profile::apply_group_patch(
                    &location,
                    &keys,
                    &GroupProjection {
                        username: group.into(),
                        fields: group_fields,
                        detail_fields: None,
                        members: vec![],
                        complete_roster: false,
                    },
                    &options,
                )?;
            }
            let accepted: Vec<_> = reply
                .members
                .iter()
                .filter(|m| rpc.cgi == 179 || m.status == Some(0))
                .collect();
            if matches!(rpc.cgi, 119 | 120) {
                changed = true;
                let member_pinyin: BTreeMap<_, _> = wechat_protocol::decode_group_member_pinyin(
                    rpc,
                    raw,
                    requested(&attempt.action),
                )?
                .into_iter()
                .map(|entry| {
                    (
                        entry.username,
                        (entry.nickname_initials, entry.nickname_pinyin),
                    )
                })
                .collect();
                let mut members = Vec::new();
                if rpc.cgi == 119 {
                    wechat_profile::apply_contact_patch(
                        &location,
                        &keys,
                        &ContactProjection {
                            username: attempt.own.clone(),
                            fields: RawFields::new(),
                        },
                        &options,
                    )?;
                    members.push(NativeMemberPatch {
                        flags: NativeFieldPatch::Keep,
                        opaque: NativeFieldPatch::Keep,
                        username: attempt.own.clone(),
                        display: NativeFieldPatch::Keep,
                    });
                }
                let existing_nicknames: BTreeMap<String, Option<String>> = if accepted.is_empty() {
                    BTreeMap::new()
                } else if let Ok(reader) = self.profile_reader_owned(account) {
                    if accepted.len() <= 16 {
                        accepted
                            .iter()
                            .filter_map(|member| {
                                reader
                                    .contact(&member.username)
                                    .ok()
                                    .map(|contact| (member.username.clone(), contact.nickname))
                            })
                            .collect()
                    } else {
                        reader
                            .contact_pinyin()
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(user, row)| (user, row.nick_name))
                            .collect()
                    }
                } else {
                    BTreeMap::new()
                };
                for member in &accepted {
                    let mut fields = RawFields::new();
                    let nick_changed = member.nickname.as_ref().is_some_and(|nick| {
                        let prior = existing_nicknames
                            .get(&member.username)
                            .and_then(|prior| prior.as_deref());
                        prior.is_some() && prior != Some(nick.as_str())
                    });
                    if let Some(nick) = &member.nickname {
                        fields.insert("nick_name".into(), SqlValue::Text(nick.clone()));
                    }
                    if let Some((initials, quan_pin)) = member_pinyin.get(&member.username) {
                        if !initials.is_empty() {
                            fields
                                .insert("pin_yin_initial".into(), SqlValue::Text(initials.clone()));
                        } else if nick_changed {
                            fields.insert("pin_yin_initial".into(), SqlValue::Text(String::new()));
                        }
                        if !quan_pin.is_empty() {
                            fields.insert("quan_pin".into(), SqlValue::Text(quan_pin.clone()));
                        } else if nick_changed {
                            fields.insert("quan_pin".into(), SqlValue::Text(String::new()));
                        }
                    } else if nick_changed {
                        fields.insert("pin_yin_initial".into(), SqlValue::Text(String::new()));
                        fields.insert("quan_pin".into(), SqlValue::Text(String::new()));
                    }
                    wechat_profile::apply_contact_patch(
                        &location,
                        &keys,
                        &ContactProjection {
                            username: member.username.clone(),
                            fields,
                        },
                        &options,
                    )?;
                    members.push(NativeMemberPatch {
                        flags: NativeFieldPatch::Keep,
                        opaque: NativeFieldPatch::Keep,
                        username: member.username.clone(),
                        display: NativeFieldPatch::Keep,
                    });
                }
                wechat_profile::apply_native_roster_patch(
                    &location,
                    &keys,
                    &NativeRosterPatch {
                        username: group.into(),
                        members,
                        complete_roster: false,
                        administrator_ids: None,
                    },
                    &options,
                )?;
            } else if rpc.cgi == 179 {
                changed = true;
                wechat_profile::apply_native_group_edit(
                    &location,
                    &keys,
                    group,
                    NativeGroupEdit::RemoveMembers(
                        &accepted
                            .iter()
                            .map(|m| m.username.clone())
                            .collect::<Vec<_>>(),
                    ),
                    &options,
                )?;
            } else {
                let edit = match &attempt.action {
                    GroupMutation::Rename { name, .. } => {
                        changed = true;
                        let mut fields = RawFields::new();
                        fields.insert("nick_name".into(), SqlValue::Text(name.clone()));
                        // Clear stale pinyin from the previous group name so sorting
                        // derives from the new name until the server's contact update arrives.
                        fields.insert("pin_yin_initial".into(), SqlValue::Text(String::new()));
                        fields.insert("quan_pin".into(), SqlValue::Text(String::new()));
                        wechat_profile::apply_contact_patch(
                            &location,
                            &keys,
                            &ContactProjection {
                                username: group.into(),
                                fields,
                            },
                            &options,
                        )?;
                        continue;
                    }
                    GroupMutation::Leave { .. } if rpc.opcode == Some(16) => {
                        NativeGroupEdit::Leave { own: &attempt.own }
                    }
                    GroupMutation::MyName { display_name, .. } => NativeGroupEdit::MyName {
                        own: &attempt.own,
                        display: display_name,
                    },
                    GroupMutation::Mute { muted, .. } => NativeGroupEdit::Notifications {
                        muted: *muted,
                        clear_minimized: rpc.opcode == Some(74),
                        own: &attempt.own,
                    },
                    GroupMutation::ClearAnnouncement { .. } => NativeGroupEdit::ClearAnnouncement,
                    _ => continue,
                };
                wechat_profile::apply_native_group_edit(&location, &keys, group, edit, &options)?;
                changed = true;
            }
        }
        if changed {
            if let Some(target) = target {
                self.mark_group_revision(account, target, &op.id)?;
            }
            self.group_mutation_event(op, attempt, receipts.replies.len())?;
        }
        Ok(())
    }
    fn group_mutation_event(
        &self,
        op: &Operation,
        attempt: &Attempt,
        receipt_count: usize,
    ) -> Result<()> {
        if let GroupMutation::Pin { thread_id, .. } = &attempt.action {
            self.store.append_event_once(&op.account_id, &format!("thread-pin:{}:{receipt_count}", op.id), "thread.updated", &json!({"operationId":op.id,"threadId":thread_id,"origin":"native_mutation","refetchRequired":true}))?;
            return Ok(());
        }
        if let GroupMutation::Mute { thread_id, .. } = &attempt.action {
            if !thread_id.ends_with("@chatroom") {
                self.store.append_event_once(
                    &op.account_id,
                    &format!("contact-mutation:{}:{receipt_count}", op.id),
                    "contacts.updated",
                    &json!({"operationId":op.id,"contactId":thread_id,"origin":"native_mutation"}),
                )?;
                return Ok(());
            }
        }
        self.store.append_event_once(&op.account_id, &format!("group-mutation:{}:{receipt_count}", op.id), "group.updated", &json!({"operationId":op.id,"action":action_name(&attempt.action),"groupId":op.result["groupId"],"source":"native_mutation","remoteOutcome":"accepted_steps","receiptCount":receipt_count,"profileProjection":"partial"}))?;
        Ok(())
    }
    pub(crate) fn repair_group_mutations(&self, account: &str) -> Result<usize> {
        let mut repaired = 0;
        for record in self.store.projecting_group_mutations(account)? {
            let (attempt, receipts) = self.load_group_attempt(&record)?;
            let mut op = record.operation;
            op.result["steps"] = json!([]);
            let mut fully_accepted = receipts.replies.len() == attempt.requests.len();
            for (rpc, raw) in attempt.requests.iter().zip(&receipts.replies) {
                if rpc.cgi == 119 {
                    if let Some(id) = observed_created_group(raw) {
                        op.result["groupId"] = json!(id);
                    }
                }
                if let Ok(reply) = decode_group_mutation(rpc, raw, requested(&attempt.action)) {
                    self.summarize_group_reply(&mut op, rpc, &reply);
                    let cleanup = matches!(attempt.action, GroupMutation::Leave { .. })
                        && matches!(rpc.opcode, Some(4 | 7));
                    fully_accepted &= !reply.uncertain && (reply.accepted || cleanup);
                    if matches!(rpc.cgi, 119 | 120 | 179) {
                        op.result["unconfirmedMembers"] = json!(requested(&attempt.action)
                            .iter()
                            .filter(|name| !reply.members.iter().any(|m| &m.username == *name))
                            .collect::<Vec<_>>());
                        op.result["memberOutcome"] = json!(if reply.members.len()
                            == requested(&attempt.action).len()
                            && reply
                                .members
                                .iter()
                                .all(|m| rpc.cgi == 179 || m.status == Some(0))
                        {
                            "accepted"
                        } else {
                            "partial"
                        });
                    }
                } else {
                    fully_accepted = false;
                }
            }
            if self
                .project_group_receipts(&op, &attempt, &receipts)
                .is_ok()
            {
                op.result["profileProjection"] = json!(if fully_accepted
                    && matches!(attempt.action, GroupMutation::Pin { .. })
                {
                    "complete"
                } else {
                    "partial"
                });
                op.updated_at = now();
                if fully_accepted && record.phase == "needs_review" {
                    // A retained verified response can resolve a decoder gap.
                    // This branch performs local writes only, with no RPC.
                    op.state = "succeeded".into();
                    op.result["remoteOutcome"] = json!("accepted");
                    op.result.as_object_mut().map(|r| r.remove("code"));
                    self.store
                        .advance_group_mutation(&op, "projecting", record.step)?;
                    self.store
                        .advance_group_mutation(&op, "succeeded", record.step)?;
                    repaired += 1;
                    continue;
                }
                let phase = if record.phase == "projecting" {
                    "succeeded"
                } else {
                    &record.phase
                };
                self.store.advance_group_mutation(&op, phase, record.step)?;
                repaired += 1;
            } else {
                // Even an unsupported local layout must not hide a created
                // group identity recovered from a retained response.
                self.store
                    .advance_group_mutation(&op, &record.phase, record.step)?;
            }
        }
        Ok(repaired)
    }
}

#[cfg(test)]
#[path = "groups_tests.rs"]
pub(super) mod tests;
