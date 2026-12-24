//! A recall has one durable target claim and at most one native submission.
use super::*;
use std::collections::HashMap;
use wechat_error::codes;
use wechat_protocol::{MessageRecall, MessageRecallReply};
use wechat_store::{AdmittedRecall, RecallAdmission, StoredMessageRecall};

#[path = "outgoing_recall_batch.rs"]
mod batch;
pub use batch::{ExpiredRecall, RecallTarget, RecallsExpired};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecallAttempt {
    message_id: String,
    own_username: String,
    own_uin: u32,
    request: MessageRecall,
    message_type: i64,
    authorization_generation: String,
    ownership_generation: String,
    logout_epoch: Option<Vec<u8>>,
}

/// A recall checked against its saved message but not stored yet.
struct PlannedRecall {
    attempt: RecallAttempt,
    operation: Operation,
}

/// A checked recall request to store under its key.
struct CheckedRecall {
    key: String,
    request_hash: String,
    recall: RecallPlan,
}

enum RecallPlan {
    /// The message already has a recall.
    Existing(Operation),
    New(Box<PlannedRecall>),
}

impl RecallPlan {
    fn operation(&self) -> &Operation {
        match self {
            Self::Existing(operation) => operation,
            Self::New(planned) => &planned.operation,
        }
    }
}

/// A queued recall whose message was read again just before submission.
struct ReadyRecall {
    operation: Operation,
    attempt: RecallAttempt,
    message: wechat_profile::Message,
}

fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn exact_server(value: &str) -> bool {
    value
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == value)
}
fn purpose(id: &str) -> String {
    format!("message-recall:{id}")
}
fn result(attempt: &RecallAttempt, status: &str, remote: &str) -> Value {
    json!({"messageId":attempt.message_id,"threadId":attempt.request.peer_username,"serverId":attempt.request.server_id,"status":status,"remoteOutcome":remote,"serviceCode":null,"retryable":false,"profileProjection":"pending"})
}

impl Core {
    fn recall_attempt(&self, record: &StoredMessageRecall) -> Result<RecallAttempt> {
        let op = &record.operation;
        let attempt: RecallAttempt = serde_json::from_slice(&self.vault.open_record(
            &op.account_id,
            &purpose(&op.id),
            &record.encrypted_request,
        )?)?;
        if op.kind != "message_recall"
            || op.result["messageId"] != attempt.message_id
            || op.result["threadId"] != attempt.request.peer_username
            || op.result["serverId"] != attempt.request.server_id
        {
            bail!(codes::RECALL_OPERATION_IDENTITY_CONFLICT);
        }
        attempt.request.validate()?;
        Ok(attempt)
    }

    /// Admit one exact own message, return immediately, and let the server own
    /// the attempt. Disconnecting the caller never cancels or resubmits it.
    pub async fn recall_message(
        self: &Arc<Self>,
        account: &str,
        message: &str,
        expected_server_id: &str,
        key: &str,
    ) -> Result<Operation> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        if !exact_server(expected_server_id) || key.is_empty() || key.len() > 200 {
            bail!(codes::INVALID_RECALL_REQUEST);
        }
        crate::source_message_id(message)?;
        let core = self.clone();
        let account = account.to_owned();
        let message = message.to_owned();
        let server = expected_server_id.to_owned();
        let key = key.to_owned();
        let operation_guard = self.lock_operation(&account, "group_recall").await?;
        let guard = self.lock_account(&account).await?;
        let worker_account = account.clone();
        let (operation, created) = blocking(move || {
            let _guard = guard;
            let now = chrono::Utc::now().timestamp();
            core.admit_message_recall(&account, &message, &server, &key, now)
        })
        .await?;
        if created {
            let core = self.clone();
            let id = operation.id.clone();
            tokio::spawn(async move {
                let outcome = async {
                    let guard = core.lock_account(&worker_account).await?;
                    let worker = core.clone();
                    let account = worker_account.clone();
                    let operation_id = id.clone();
                    blocking(move || {
                        let _operation = operation_guard;
                        let mut permit = crate::account_network::AccountNetworkPermit {
                            guard: Some(guard),
                            runtime: tokio::runtime::Handle::current(),
                        };
                        let at = chrono::Utc::now().timestamp();
                        worker.execute_recall(&account, &operation_id, at, |state, request| {
                            permit.transfer(&worker, &account, || {
                                worker.native_request(&account, state, async |operation| {
                                    operation.recall_message(request).await
                                })
                            })
                        })
                    })
                    .await
                }
                .await;
                if outcome.is_err() {
                    let _ = core.hold_interrupted_recall(&worker_account, &id);
                }
            });
        }
        Ok(operation)
    }

    fn admit_message_recall(
        &self,
        account: &str,
        message: &str,
        server: &str,
        key: &str,
        at: i64,
    ) -> Result<(Operation, bool)> {
        if !exact_server(server) || key.is_empty() || key.len() > 200 {
            bail!(codes::INVALID_RECALL_REQUEST);
        }
        crate::source_message_id(message)?;
        let request_hash = hash(&(account, message, server))?;
        if let Some(prior) = self.prior_recall(account, message, server, key, &request_hash)? {
            return Ok((prior, false));
        }
        let planned = self.plan_recall(account, message, server, at)?;
        self.store_recalls(
            account,
            &[CheckedRecall {
                key: key.to_owned(),
                request_hash,
                recall: RecallPlan::New(Box::new(planned)),
            }],
        )?
        .pop()
        .context(codes::RECALL_OPERATION_IDENTITY_CONFLICT)
    }

    /// The operation already stored for this key, or for this exact message
    /// under another key.
    fn prior_recall(
        &self,
        account: &str,
        message: &str,
        server: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<Operation>> {
        if let Some(prior) = self
            .store
            .message_recall_by_key(account, key, request_hash)?
        {
            return self.reconcile_recall(prior).map(Some);
        }
        self.store
            .message_recall_by_source(account, key, request_hash, &hash(&(message, server))?)?
            .map(|prior| self.reconcile_recall(prior))
            .transpose()
    }

    /// Check one message against the saved profile and decide how its recall
    /// starts. Nothing is stored.
    fn plan_recall(
        &self,
        account: &str,
        message: &str,
        server: &str,
        at: i64,
    ) -> Result<PlannedRecall> {
        let state = self.account_state(account)?;
        let reader = self.profile_reader_owned(account)?;
        let target = reader.message(
            &crate::source_message_id(message)?,
            Some(&state.own_username),
        )?;
        if target.server_message_id.as_deref() != Some(server) {
            bail!(codes::RECALL_TARGET_CHANGED);
        }
        let peer = target
            .peer
            .as_deref()
            .filter(|p| {
                !p.is_empty()
                    && p.len() <= 512
                    && !p.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            .context(codes::RECALL_TARGET_UNAVAILABLE)?;
        let source_local = target
            .id
            .local_id
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .context(codes::RECALL_TARGET_UNAVAILABLE)?;
        let created_at = u32::try_from(target.create_time)
            .ok()
            .filter(|n| *n > 0)
            .context(codes::RECALL_TARGET_UNAVAILABLE)?;
        let cipher = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let attempt = RecallAttempt {
            message_id: message.to_owned(),
            own_username: state.own_username.clone(),
            own_uin: state.uin,
            request: MessageRecall::for_source(
                peer.into(),
                server.to_owned(),
                source_local,
                created_at,
            ),
            message_type: target.message_type,
            authorization_generation: format!("{:x}", Sha256::digest(&cipher)),
            ownership_generation: self.ownership_generation.clone(),
            logout_epoch: self.store.runtime(account, "logout-epoch")?,
        };
        let marker = self.observe_profile_recall(account, &target)?;
        let self_owned = target.outgoing == Some(true)
            && target.sender.as_deref() == Some(state.own_username.as_str());
        let pending = matches!(target.raw_fields.get("status"),Some(wechat_profile::SqlValue::Integer(n)) if n=="7");
        let (op_state, status, remote) = if marker.is_some() {
            ("succeeded", "already_recalled", "confirmed")
        } else if !self_owned {
            ("failed", "not_self", "not_attempted")
        } else if pending {
            ("failed", "unavailable", "not_attempted")
        } else if !crate::recall_window::recallable_kind(&target)
            || !crate::recall_window::recallable_chat(peer)
        {
            ("failed", "not_eligible", "not_attempted")
        } else {
            self.check_recall_window(account, &target, at)?;
            ("queued", "pending", "not_attempted")
        };
        if op_state == "queued"
            && (self
                .store
                .runtime(account, "validated-generation")?
                .as_deref()
                != Some(self.ownership_generation.as_bytes())
                || self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
                || !self.store.saved_login_authorization_current(
                    account,
                    &cipher,
                    attempt.logout_epoch.as_deref(),
                )?)
        {
            // Unauthenticated requests do not permanently claim a target.
            // The worker still performs the atomic generation check.
            bail!(codes::AUTH_REQUIRED);
        }
        let stamp = now();
        let operation = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.to_owned(),
            kind: "message_recall".into(),
            state: op_state.into(),
            result: result(&attempt, status, remote),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        Ok(PlannedRecall { attempt, operation })
    }

    /// Store checked recalls and their keys together, or none of them. Returns
    /// each operation, in order, and whether the caller must run it.
    fn store_recalls(
        &self,
        account: &str,
        recalls: &[CheckedRecall],
    ) -> Result<Vec<(Operation, bool)>> {
        struct Row {
            encrypted: Vec<u8>,
            target_key: String,
            source_key: String,
        }
        let mut rows = Vec::with_capacity(recalls.len());
        for checked in recalls {
            rows.push(match &checked.recall {
                RecallPlan::Existing(_) => None,
                RecallPlan::New(planned) => {
                    let PlannedRecall { attempt, operation } = planned.as_ref();
                    Some(Row {
                        encrypted: self.vault.seal(
                            account,
                            &purpose(&operation.id),
                            &serde_json::to_vec(attempt)?,
                        )?,
                        target_key: hash(&(
                            account,
                            &attempt.request.peer_username,
                            &attempt.request.server_id,
                        ))?,
                        source_key: hash(&(&attempt.message_id, &attempt.request.server_id))?,
                    })
                }
            });
        }
        let admissions: Vec<_> = recalls
            .iter()
            .zip(&rows)
            .map(|(checked, row)| {
                let operation = checked.recall.operation();
                RecallAdmission {
                    key: &checked.key,
                    request_hash: &checked.request_hash,
                    recall: match row {
                        None => AdmittedRecall::Existing {
                            operation_id: &operation.id,
                        },
                        Some(row) => AdmittedRecall::New {
                            operation,
                            target_key: &row.target_key,
                            source_key: &row.source_key,
                            encrypted: &row.encrypted,
                        },
                    },
                }
            })
            .collect();
        self.store
            .admit_message_recalls(account, &admissions)?
            .into_iter()
            .map(|(record, created)| {
                let should_run = created && record.phase == "queued";
                let operation = if should_run {
                    record.operation
                } else {
                    self.reconcile_recall(record)?
                };
                Ok((operation, should_run))
            })
            .collect()
    }

    /// Re-read the source-qualified row just before submission. Content is never
    /// a selector, and an opaque local ID alone never identifies a recall target.
    /// A message whose time ran out while its recall was queued is refused.
    /// Returns the message, or `None` when it is already recalled.
    fn current_recall_target(
        &self,
        account: &str,
        attempt: &RecallAttempt,
        state: &AccountState,
        at: i64,
    ) -> Result<Option<wechat_profile::Message>> {
        if state.own_username != attempt.own_username || state.uin != attempt.own_uin {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let target = self.profile_reader_owned(account)?.message(
            &crate::source_message_id(&attempt.message_id)?,
            Some(&state.own_username),
        )?;
        if target.server_message_id.as_deref() != Some(attempt.request.server_id.as_str())
            || target.peer.as_deref() != Some(attempt.request.peer_username.as_str())
            || target.id.local_id != attempt.request.local_id.to_string()
            || target.create_time != i64::from(attempt.request.create_time)
        {
            bail!(codes::RECALL_TARGET_CHANGED);
        }
        if self.observe_profile_recall(account, &target)?.is_some() {
            return Ok(None);
        }
        if target.message_type != attempt.message_type
            || target.outgoing != Some(true)
            || target.sender.as_deref() != Some(attempt.own_username.as_str())
            || matches!(target.raw_fields.get("status"),Some(wechat_profile::SqlValue::Integer(n)) if n=="7")
        {
            bail!(codes::RECALL_TARGET_CHANGED);
        }
        self.check_recall_window(account, &target, at)?;
        Ok(Some(target))
    }

    fn execute_recall<F>(&self, account: &str, id: &str, at: i64, remote: F) -> Result<Operation>
    where
        F: FnOnce(&mut AccountState, &MessageRecall) -> Result<MessageRecallReply>,
    {
        self.execute_recalls(
            account,
            &[id.to_owned()],
            || at,
            |state, requests| remote(state, &requests[0]).map(|reply| vec![Some(reply)]),
        )?
        .pop()
        .context(codes::RECALL_OPERATION_IDENTITY_CONFLICT)
    }

    /// Submit the queued recalls among `ids` in one call of `remote`, which
    /// answers them in order; `None` leaves that message's outcome unknown.
    /// Every other recall settles on its own. `now` is the time in Unix seconds,
    /// read again as the batch goes on. Returns the operations in the order of
    /// `ids`.
    fn execute_recalls<F>(
        &self,
        account: &str,
        ids: &[String],
        now: impl Fn() -> i64,
        remote: F,
    ) -> Result<Vec<Operation>>
    where
        F: FnOnce(&mut AccountState, &[MessageRecall]) -> Result<Vec<Option<MessageRecallReply>>>,
    {
        let mut session = None;
        let mut ready = Vec::new();
        let mut settled = HashMap::new();
        for id in ids {
            match self.preflight_recall(account, id, now())? {
                Ok((recall, state, expected)) => {
                    session = Some((state, expected));
                    ready.push(recall);
                }
                Err(operation) => {
                    settled.insert(id.clone(), *operation);
                }
            }
        }
        if let Some((mut state, expected)) = session {
            let fence = self.session_fence(account)?;
            let desired = self.store.runtime(account, "desired")?;
            // Reading a large batch takes a while, so its first messages may have
            // run out of time since they were checked.
            let (ready, expired) = self.drop_expired_recalls(account, ready, now())?;
            let (submitted, unsent) = self.claim_ready_recalls(account, ready, &expected)?;
            settled.extend(
                expired
                    .into_iter()
                    .chain(unsent)
                    .map(|op| (op.id.clone(), op)),
            );
            if !submitted.is_empty() {
                let requests: Vec<_> = submitted
                    .iter()
                    .map(|recall| recall.attempt.request.clone())
                    .collect();
                let replies = remote(&mut state, &requests)
                    .ok()
                    .filter(|replies| replies.len() == requests.len())
                    .unwrap_or_else(|| vec![None; requests.len()]);
                let mut accepted = Vec::new();
                for (mut recall, reply) in submitted.into_iter().zip(replies) {
                    if self.retain_recall_reply(&mut recall.operation, reply)? {
                        accepted.push(recall);
                    } else {
                        settled.insert(recall.operation.id.clone(), recall.operation);
                    }
                }
                if !accepted.is_empty() {
                    // An older callback cannot replace a newer login/logout.
                    let installed = self
                        .save_network_state(account, &state, &expected, &fence, desired.as_deref())
                        .is_ok();
                    for mut recall in accepted {
                        recall.operation.result["authorizationSaved"] = json!(installed);
                        let operation = self.finish_confirmed_recall(
                            recall.operation,
                            &recall.attempt,
                            "recalled",
                            true,
                        )?;
                        settled.insert(operation.id.clone(), operation);
                    }
                }
            }
        }
        ids.iter()
            .map(|id| {
                settled
                    .remove(id)
                    .context(codes::RECALL_OPERATION_IDENTITY_CONFLICT)
            })
            .collect()
    }

    /// Read one stored recall and its message again. `Err` holds an operation
    /// that needs no submission.
    #[allow(clippy::type_complexity)]
    fn preflight_recall(
        &self,
        account: &str,
        id: &str,
        at: i64,
    ) -> Result<std::result::Result<(ReadyRecall, AccountState, Vec<u8>), Box<Operation>>> {
        let record = self.store.message_recall(account, id)?;
        if record.phase != "queued" {
            return Ok(Err(Box::new(self.reconcile_recall(record)?)));
        }
        let attempt = self.recall_attempt(&record)?;
        let mut op = record.operation;
        let preflight = (|| -> Result<Option<(AccountState, Vec<u8>, wechat_profile::Message)>> {
            if self.stopping.load(Ordering::Acquire) {
                bail!(codes::SERVICE_STOPPING);
            }
            let state = self.account_state(account)?;
            let Some(message) = self.current_recall_target(account, &attempt, &state, at)? else {
                return Ok(None);
            };
            let cipher = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            if attempt.ownership_generation != self.ownership_generation
                || format!("{:x}", Sha256::digest(&cipher)) != attempt.authorization_generation
            {
                bail!(codes::AUTHORIZATION_GENERATION_CHANGED);
            }
            attempt.request.validate()?;
            Ok(Some((state, cipher, message)))
        })();
        Ok(match preflight {
            Ok(Some((state, cipher, message))) => Ok((
                ReadyRecall {
                    operation: op,
                    attempt,
                    message,
                },
                state,
                cipher,
            )),
            Ok(None) => Err(Box::new(self.finish_confirmed_recall(
                op,
                &attempt,
                "already_recalled",
                false,
            )?)),
            Err(error) => {
                self.fail_preflight(&mut op, &error)?;
                Err(Box::new(op))
            }
        })
    }

    fn fail_preflight(&self, op: &mut Operation, error: &anyhow::Error) -> Result<()> {
        if let Some(expired) = crate::recall_window::RecallExpired::find(error) {
            op.result["reason"] = json!(expired.limit().as_str());
        }
        let code = if codes::RECALL_WINDOW_EXPIRED.is(error) {
            codes::RECALL_WINDOW_EXPIRED.as_str()
        } else {
            "recall_preflight_failed"
        };
        self.fail_unsent_recall(op, code)
    }

    /// Fail the ready recalls whose message is past its limit at `at`. Returns
    /// the rest and the failed operations.
    fn drop_expired_recalls(
        &self,
        account: &str,
        ready: Vec<ReadyRecall>,
        at: i64,
    ) -> Result<(Vec<ReadyRecall>, Vec<Operation>)> {
        let (mut current, mut expired) = (Vec::new(), Vec::new());
        for mut recall in ready {
            match self.check_recall_window(account, &recall.message, at) {
                Ok(()) => current.push(recall),
                Err(error) => {
                    self.fail_preflight(&mut recall.operation, &error)?;
                    expired.push(recall.operation);
                }
            }
        }
        Ok((current, expired))
    }

    /// Cross the durable submission boundary for all of these recalls at once.
    /// Returns those to submit and the operations of those that must not be: when
    /// the session changed, that is every one of them.
    fn claim_ready_recalls(
        &self,
        account: &str,
        ready: Vec<ReadyRecall>,
        expected: &[u8],
    ) -> Result<(Vec<ReadyRecall>, Vec<Operation>)> {
        let recalls: Vec<_> = ready
            .iter()
            .map(|recall| {
                (
                    recall.operation.id.as_str(),
                    recall.attempt.logout_epoch.as_deref(),
                )
            })
            .collect();
        let claimed = self
            .store
            .claim_message_recalls(account, &recalls, expected, &self.ownership_generation)
            .ok();
        let (mut submitted, mut unsent) = (Vec::new(), Vec::new());
        for (index, mut recall) in ready.into_iter().enumerate() {
            if claimed.as_ref().is_some_and(|claimed| claimed[index]) {
                // The durable submitting state exists before the single call.
                // All I/O and parsing errors after it are uncertain, even if
                // no bytes were sent.
                recall.operation.state = "running".into();
                recall.operation.result["remoteOutcome"] = json!("unknown");
                submitted.push(recall);
                continue;
            }
            let record = self.store.message_recall(account, &recall.operation.id)?;
            unsent.push(if record.phase == "queued" {
                self.fail_unsent_recall(&mut recall.operation, "authorization_generation_changed")?;
                recall.operation
            } else {
                self.reconcile_recall(record)?
            });
        }
        Ok((submitted, unsent))
    }

    fn fail_unsent_recall(&self, op: &mut Operation, code: &str) -> Result<()> {
        op.state = "failed".into();
        op.result["status"] = json!(if code == codes::RECALL_WINDOW_EXPIRED.as_str() {
            "not_eligible"
        } else {
            "unavailable"
        });
        op.result["code"] = json!(code);
        op.updated_at = now();
        self.store.save_message_recall_progress(op, "failed")
    }

    /// Store what the service said about one submitted recall, before any
    /// projection. Returns whether it was accepted.
    fn retain_recall_reply(
        &self,
        op: &mut Operation,
        reply: Option<MessageRecallReply>,
    ) -> Result<bool> {
        op.updated_at = now();
        let Some(reply) = reply else {
            op.state = "needs_review".into();
            op.result["status"] = json!("needs_review");
            op.result["remoteOutcome"] = json!("unknown");
            op.result["code"] = json!("recall_outcome_unknown");
            self.store
                .save_message_recall_progress(op, "needs_review")?;
            return Ok(false);
        };
        op.result["serviceCode"] = json!(reply.service_code);
        if reply.accepted {
            op.result["remoteOutcome"] = json!("accepted");
            self.store.save_message_recall_progress(op, "accepted")?;
        } else {
            op.state = "failed".into();
            op.result["status"] = json!("not_eligible");
            op.result["remoteOutcome"] = json!("rejected");
            self.store.save_message_recall_progress(op, "failed")?;
        }
        Ok(reply.accepted)
    }

    fn finish_confirmed_recall(
        &self,
        mut op: Operation,
        attempt: &RecallAttempt,
        status: &str,
        accepted: bool,
    ) -> Result<Operation> {
        let projected = self
            .apply_confirmed_recall(
                &op.account_id,
                &attempt.request.peer_username,
                &attempt.request.server_id,
                None,
                if accepted { "outgoing" } else { "reconciled" },
                &op.id,
            )
            .is_ok();
        let marker = self.store.recall_marker(
            &op.account_id,
            &attempt.request.peer_username,
            &attempt.request.server_id,
        )?;
        if marker.is_none() {
            op.state = "needs_review".into();
            op.result["status"] = json!("needs_review");
            op.result["code"] = json!("recall_marker_pending");
            op.updated_at = now();
            self.store.save_message_recall_progress(&op, "accepted")?;
            return Ok(op);
        }
        op.state = "succeeded".into();
        op.result["status"] = json!(status);
        if !accepted {
            op.result["remoteOutcome"] = json!("confirmed");
        }
        op.result["profileProjection"] = json!(if projected { "complete" } else { "pending" });
        if let Some(result) = op.result.as_object_mut() {
            result.remove("code");
        }
        op.updated_at = now();
        self.store.save_message_recall_progress(&op, "succeeded")?;
        Ok(op)
    }

    fn reconcile_recall(&self, record: StoredMessageRecall) -> Result<Operation> {
        let attempt = self.recall_attempt(&record)?;
        if record.phase == "accepted" {
            return self.finish_confirmed_recall(record.operation, &attempt, "recalled", true);
        }
        if record.phase == "succeeded" && record.operation.result["profileProjection"] == "pending"
        {
            let status = if record.operation.result["status"] == "recalled" {
                "recalled"
            } else {
                "already_recalled"
            };
            let accepted = record.operation.result["remoteOutcome"] == "accepted";
            return self.finish_confirmed_recall(record.operation, &attempt, status, accepted);
        }
        if record.phase == "needs_review" {
            // A later official import can provide confirmation even before a
            // sync control created the sidecar marker. Reconcile the same row.
            if let Ok(target) = self
                .profile_reader_owned(&record.operation.account_id)
                .and_then(|reader| {
                    Ok(reader.message(
                        &crate::source_message_id(&attempt.message_id)?,
                        Some(&attempt.own_username),
                    )?)
                })
            {
                if target.server_message_id.as_deref() == Some(attempt.request.server_id.as_str())
                    && target.peer.as_deref() == Some(attempt.request.peer_username.as_str())
                    && target.create_time == i64::from(attempt.request.create_time)
                {
                    let _ = self.observe_profile_recall(&record.operation.account_id, &target);
                }
            }
            if self
                .store
                .recall_marker(
                    &record.operation.account_id,
                    &attempt.request.peer_username,
                    &attempt.request.server_id,
                )?
                .is_some()
            {
                return self.finish_confirmed_recall(
                    record.operation,
                    &attempt,
                    "already_recalled",
                    false,
                );
            }
        }
        Ok(record.operation)
    }
    fn hold_interrupted_recall(&self, account: &str, id: &str) -> Result<()> {
        let record = self.store.message_recall(account, id)?;
        let mut op = record.operation;
        let phase = match record.phase.as_str() {
            "queued" => {
                op.state = "failed".into();
                op.result["status"] = json!("unavailable");
                "failed"
            }
            "submitting" => {
                op.state = "needs_review".into();
                op.result["status"] = json!("needs_review");
                "needs_review"
            }
            "accepted" => {
                op.state = "needs_review".into();
                op.result["status"] = json!("needs_review");
                "accepted"
            }
            _ => return Ok(()),
        };
        op.result["code"] = json!("operation_interrupted");
        op.updated_at = now();
        self.store.save_message_recall_progress(&op, phase)
    }
    pub(super) fn recover_outgoing_recall_projections(&self, account: &str) -> Result<()> {
        for record in self.store.accepted_message_recalls(account)? {
            self.reconcile_recall(record)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::sync::atomic::AtomicUsize;

    /// Ten seconds after the fixture message was sent.
    pub(super) const NOW: i64 = 110;

    pub(super) fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>, String) {
        let temporary = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let state = AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: vec![b'A'; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 7,
            own_username: "synthetic_self".into(),
            cookie: vec![1; 15],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::bytes(
                    1,
                    &wechat_protocol::protobuf::buffer(b"synthetic-a"),
                ),
                wechat_protocol::protobuf::bytes(
                    2,
                    &wechat_protocol::protobuf::buffer(b"synthetic-b"),
                ),
            ])
            .unwrap(),
            key_info: vec![4; 180],
            database_password: vec![42; 32],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        core.test_managed_profile("one", &state).unwrap();
        let source = core
            .project_accepted_text(
                "one",
                "peer",
                "Synthetic own text",
                100,
                &u64::MAX.to_string(),
                "send-synthetic",
            )
            .unwrap();
        let id = crate::message_id(&source).unwrap();
        (temporary, store, core, id)
    }
    fn admit(core: &Core, id: &str, key: &str) -> Operation {
        let (op, created) = core
            .admit_message_recall("one", id, &u64::MAX.to_string(), key, NOW)
            .unwrap();
        assert!(created);
        op
    }
    fn accepted() -> Result<MessageRecallReply> {
        Ok(MessageRecallReply {
            accepted: true,
            service_code: 0,
        })
    }
    fn original_sql(core: &Core, id: &str, sql: &str) {
        let source = crate::source_message_id(id).unwrap();
        let keys: Value = serde_json::from_slice(
            &std::fs::read(core.store.keys_file("one").unwrap().unwrap()).unwrap(),
        )
        .unwrap();
        let key = keys["databases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|key| key["relativePath"] == source.database)
            .unwrap()["rawPageKeyBase64"]
            .as_str()
            .unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(key)
            .unwrap();
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let (location, _) = core.profile_location_keys("one").unwrap();
        let db =
            rusqlite::Connection::open(location.root().join("db_storage").join(&source.database))
                .unwrap();
        db.execute_batch(&format!(
            "PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;"
        ))
        .unwrap();
        assert!(source
            .table
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        db.execute_batch(&sql.replace("__TABLE__", &source.table))
            .unwrap();
    }

    // WeChat answers a recall of an old message with status 0 and tells nobody.
    #[test]
    fn an_old_message_is_refused_before_anything_is_stored() {
        let (_temporary, store, core, id) = fixture();
        let days_later = 100 + 4 * 86_400;
        let error = core
            .admit_message_recall("one", &id, &u64::MAX.to_string(), "late", days_later)
            .unwrap_err();
        assert!(codes::RECALL_WINDOW_EXPIRED.is(&error));
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
        assert_eq!(
            core.message("one", &id).unwrap()["body"],
            "Synthetic own text"
        );
        // The refused request leaves its key free.
        admit(&core, &id, "late");
    }

    #[test]
    fn a_message_that_expires_while_its_recall_is_queued_is_not_sent() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let done = core
            .execute_recall("one", &op.id, 100 + 121, |_, _| {
                panic!("an expired message must not be sent")
            })
            .unwrap();
        assert_eq!(done.state, "failed");
        assert_eq!(done.result["status"], "not_eligible");
        assert_eq!(done.result["code"], "recall_window_expired");
        assert_eq!(done.result["reason"], "within_2_minutes");
        assert_eq!(done.result["remoteOutcome"], "not_attempted");
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
        assert_eq!(core.message("one", &id).unwrap()["recall"], Value::Null);
    }

    #[test]
    fn a_file_has_a_longer_limit_and_a_payment_none() {
        let server = u64::MAX.to_string();
        let as_subtype = |subtype: i64| {
            let (temporary, store, core, id) = fixture();
            let local_type = (subtype << 32) | 49;
            let sql = format!("UPDATE __TABLE__ SET local_type={local_type};");
            original_sql(&core, &id, &sql);
            (temporary, store, core, id)
        };
        let (_temporary, _store, core, id) = as_subtype(6);
        let late = core
            .admit_message_recall("one", &id, &server, "late", 100 + 10_801)
            .unwrap_err();
        assert!(codes::RECALL_WINDOW_EXPIRED.is(&late));
        let (_, created) = core
            .admit_message_recall("one", &id, &server, "in-time", 100 + 10_800)
            .unwrap();
        assert!(created);
        for payment in [2000, 2001] {
            let (_temporary, _store, core, id) = as_subtype(payment);
            let (op, created) = core
                .admit_message_recall("one", &id, &server, "payment", NOW)
                .unwrap();
            assert!(!created);
            assert_eq!(op.state, "failed");
            assert_eq!(op.result["status"], "not_eligible");
            assert_eq!(op.result["remoteOutcome"], "not_attempted");
        }
    }

    #[test]
    fn accepted_recall_preserves_exact_row_and_replays_all_keys_without_transport() {
        let (_temporary, store, core, id) = fixture();
        let before = core.message("one", &id).unwrap();
        let op = admit(&core, &id, "first");
        let calls = AtomicUsize::new(0);
        let done = core
            .execute_recall("one", &op.id, NOW, |_, request| {
                calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    store.message_recall("one", &op.id).unwrap().phase,
                    "submitting"
                );
                assert_eq!(request.server_id, u64::MAX.to_string());
                assert_eq!(request.create_time, 100);
                assert_eq!(
                    request.client_message_id,
                    format!("peer_100_{}", request.local_id)
                );
                accepted()
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["status"], "recalled");
        assert_eq!(done.result["profileProjection"], "complete");
        let after = core.message("one", &id).unwrap();
        assert_eq!(after["id"], before["id"]);
        assert_eq!(after["serverId"], before["serverId"]);
        assert_eq!(after["body"], crate::recalls::RECALLED_BODY);
        for key in ["first", "other-key"] {
            let (again, created) = core
                .admit_message_recall("one", &id, &u64::MAX.to_string(), key, NOW)
                .unwrap();
            assert!(!created);
            assert_eq!(again.id, op.id);
            assert_eq!(again.state, "succeeded");
        }
        core.execute_recall("one", &op.id, NOW, |_, _| panic!("must not submit again"))
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
        assert_eq!(
            core.cancel_operation("one", &op.id)
                .unwrap_err()
                .to_string(),
            "operation_cannot_cancel"
        );
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "message.recalled")
                .count(),
            1
        );
    }

    #[test]
    fn unknown_outcome_holds_target_across_keys_until_exact_confirmation() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let done = core
            .execute_recall("one", &op.id, NOW, |_, _| {
                bail!("synthetic connection loss")
            })
            .unwrap();
        assert_eq!(done.state, "needs_review");
        assert_eq!(done.result["remoteOutcome"], "unknown");
        assert_eq!(store.pending_message_recalls("one").unwrap(), 1);
        for key in ["first", "second", "third"] {
            let (again, created) = core
                .admit_message_recall("one", &id, &u64::MAX.to_string(), key, NOW)
                .unwrap();
            assert!(!created);
            assert_eq!(again.id, op.id);
            assert_eq!(again.state, "needs_review");
        }
        core.execute_recall("one", &op.id, NOW, |_, _| {
            panic!("unknown outcome cannot retry")
        })
        .unwrap();
        assert_eq!(
            core.cancel_operation("one", &op.id)
                .unwrap_err()
                .to_string(),
            "operation_cannot_cancel"
        );
        let (location, keys) = core.profile_location_keys("one").unwrap();
        wechat_profile::apply_recall_projection(
            &location,
            &keys,
            "peer",
            &u64::MAX.to_string(),
            None,
            &core
                .write_options("one", "synthetic-official-recall")
                .unwrap(),
        )
        .unwrap();
        let (confirmed, created) = core
            .admit_message_recall("one", &id, &u64::MAX.to_string(), "fourth", NOW)
            .unwrap();
        assert!(!created);
        assert_eq!(confirmed.id, op.id);
        assert_eq!(confirmed.result["status"], "already_recalled");
        assert_eq!(confirmed.state, "succeeded");
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
    }

    #[test]
    fn service_rejection_is_retained_without_an_age_policy_or_retry() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let done = core
            .execute_recall("one", &op.id, NOW, |_, request| {
                assert_eq!(request.create_time, 100);
                Ok(MessageRecallReply {
                    accepted: false,
                    service_code: -13,
                })
            })
            .unwrap();
        assert_eq!(done.state, "failed");
        assert_eq!(done.result["status"], "not_eligible");
        assert_eq!(done.result["serviceCode"], -13);
        assert!(store
            .recall_marker("one", "peer", &u64::MAX.to_string())
            .unwrap()
            .is_none());
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
        core.execute_recall("one", &op.id, NOW, |_, _| {
            panic!("definitive rejection must not retry")
        })
        .unwrap();
        let (again, created) = core
            .admit_message_recall("one", &id, &u64::MAX.to_string(), "second", NOW)
            .unwrap();
        assert!(!created);
        assert_eq!(again.id, op.id);
    }

    #[test]
    fn wrong_server_and_reused_local_row_never_recall_another_message() {
        let (_temporary, store, core, id) = fixture();
        assert_eq!(
            core.admit_message_recall("one", &id, "20", "first", NOW)
                .unwrap_err()
                .to_string(),
            "recall_target_changed"
        );
        let op = admit(&core, &id, "first");
        original_sql(&core, &id, "UPDATE __TABLE__ SET server_id=20;");
        let done = core
            .execute_recall("one", &op.id, NOW, |_, _| panic!("row was reused"))
            .unwrap();
        assert_eq!(done.state, "failed");
        assert_eq!(done.result["remoteOutcome"], "not_attempted");
        assert_eq!(store.pending_message_recalls("one").unwrap(), 0);
        // Even a different key returns the frozen old operation, without
        // guessing the replacement row's current identity or submitting it.
        let (again, created) = core
            .admit_message_recall("one", &id, &u64::MAX.to_string(), "second", NOW)
            .unwrap();
        assert!(!created);
        assert_eq!(again.id, op.id);
    }

    #[test]
    fn incoming_message_and_provisional_own_id_are_not_submitted() {
        for change in ["UPDATE __TABLE__ SET real_sender_id=(SELECT rowid FROM Name2Id WHERE user_name='peer');","UPDATE __TABLE__ SET status=7;"]{
            let (_temporary,_store,core,id)=fixture();original_sql(&core,&id,change);
            let (op,created)=core.admit_message_recall("one",&id,&u64::MAX.to_string(),"first", NOW).unwrap();
            assert!(!created);assert_eq!(op.state,"failed");assert!(matches!(op.result["status"].as_str(),Some("not_self"|"unavailable")));
            core.execute_recall("one", &op.id, NOW, |_,_|panic!("not an eligible own confirmed message")).unwrap();
        }
    }

    #[test]
    fn accepted_reply_cannot_restore_superseded_authorization() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let mut new_cipher = vec![];
        let done = core
            .execute_recall("one", &op.id, NOW, |state, _| {
                let stamp = now();
                let logout = Operation {
                    id: "synthetic-logout".into(),
                    account_id: "one".into(),
                    kind: "logout".into(),
                    state: "queued".into(),
                    result: json!({}),
                    created_at: stamp.clone(),
                    updated_at: stamp,
                };
                store.begin_logout(&logout, b"new-epoch")?;
                let mut newer = state.clone();
                newer.cookie = vec![9; 15];
                new_cipher =
                    core.vault
                        .seal("one", "account-state", &serde_json::to_vec(&newer)?)?;
                store.commit_login_authorization(
                    "one",
                    &new_cipher,
                    Some(b"new-epoch"),
                    &core.ownership_generation,
                )?;
                state.cookie = vec![2; 15];
                accepted()
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["authorizationSaved"], false);
        assert_eq!(
            store.runtime("one", "account-state").unwrap().unwrap(),
            new_cipher
        );
        assert_eq!(
            store.runtime("one", "logout-epoch").unwrap().unwrap(),
            b"new-epoch"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_recall_accepted_during_a_sign_out_is_saved_after_sign_in() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let done = core
            .execute_recall("one", &op.id, NOW, |_, _| {
                core.logout_local("one")?;
                accepted()
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["remoteOutcome"], "accepted");
        assert_eq!(done.result["profileProjection"], "pending");
        assert_eq!(store.pending_recall_projections("one").unwrap(), 1);
        // A sign-in clears the marker, then finishes the refused saves.
        store.clear_runtime("one", "logged-out").unwrap();
        let state = core.account_state("one").unwrap();
        core.profile_after_sign_in("one", &state).await.unwrap();
        for _ in 0..500 {
            if store.pending_recall_projections("one").unwrap() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let repaired = store.message_recall("one", &op.id).unwrap().operation;
        assert_eq!(repaired.result["profileProjection"], "complete");
        assert_eq!(store.pending_recall_projections("one").unwrap(), 0);
    }

    #[test]
    fn projection_failure_keeps_marker_and_repairs_locally_without_resubmission() {
        let (_temporary, store, core, id) = fixture();
        let op = admit(&core, &id, "first");
        let binding = store
            .runtime("one", "profile-write-binding")
            .unwrap()
            .unwrap();
        let done = core
            .execute_recall("one", &op.id, NOW, |_, _| {
                store.clear_runtime("one", "profile-write-binding")?;
                accepted()
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["profileProjection"], "pending");
        assert_eq!(
            core.message("one", &id).unwrap()["body"],
            crate::recalls::RECALLED_BODY
        );
        store
            .put_runtime("one", "profile-write-binding", &binding)
            .unwrap();
        let repaired = core
            .execute_recall("one", &op.id, NOW, |_, _| {
                panic!("local repair cannot submit")
            })
            .unwrap();
        assert_eq!(repaired.result["profileProjection"], "complete");
        assert_eq!(store.pending_recall_projections("one").unwrap(), 0);
    }
}
