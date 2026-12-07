//! Accepting or refusing a received transfer. Like a recall, an action has one
//! durable claim on its transfer and at most one submission. The service sees
//! no request ID, so an action whose reply was lost is never sent again: one
//! status query settles it when the answer is clear, and otherwise it waits at
//! `needs_review`. After a definite outcome the transfer's status is queried
//! and saved in `transferTable`, as the official client does.
use super::*;
use wechat_error::codes;
use wechat_protocol::payments::{
    TransferAction, TransferActionReply, TransferQuery, TransferRef, TransferState,
};
use wechat_store::{PaymentPhase, StoredPaymentAction, TRANSFER_ACTION};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TransferAttempt {
    message_id: String,
    server_id: String,
    own_username: String,
    own_uin: u32,
    action: TransferAction,
    transfer: TransferRef,
    authorization_generation: String,
    ownership_generation: String,
    logout_epoch: Option<Vec<u8>>,
}

/// A stored status that settles a transfer: expired, accepted, refused,
/// accepted with delayed arrival, or closed.
const SETTLED: [i64; 5] = [2, 3, 4, 5, 6];

fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn exact_server(value: &str) -> bool {
    value
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n.to_string() == value)
}
fn purpose(id: &str) -> String {
    format!("transfer-action:{id}")
}
fn action_name(action: TransferAction) -> &'static str {
    match action {
        TransferAction::Accept => "accept",
        TransferAction::Refuse => "refuse",
    }
}
/// Whether a queried status shows the action took effect.
fn carried_out(action: TransferAction, state: TransferState) -> bool {
    match action {
        TransferAction::Accept => {
            matches!(
                state,
                TransferState::Accepted | TransferState::AcceptedDelayed
            )
        }
        TransferAction::Refuse => state == TransferState::Refused,
    }
}
/// The operation status of an action that took effect.
fn done_status(action: TransferAction) -> &'static str {
    match action {
        TransferAction::Accept => "accepted",
        TransferAction::Refuse => "rejected",
    }
}
fn state_name(state: TransferState) -> &'static str {
    match state {
        TransferState::Pending => "pending",
        TransferState::Accepted => "accepted",
        TransferState::Refused => "rejected",
        TransferState::Expired => "expired",
        TransferState::AcceptedDelayed => "accepted_delayed",
        TransferState::Closed => "closed",
        TransferState::Unknown => "unknown",
    }
}
fn settle(op: &mut Operation, state: &str, status: &str, remote: &str) {
    op.state = state.into();
    op.result["status"] = json!(status);
    op.result["remoteOutcome"] = json!(remote);
    op.updated_at = now();
}

impl Core {
    fn transfer_attempt(&self, record: &StoredPaymentAction) -> Result<TransferAttempt> {
        let op = &record.operation;
        let attempt: TransferAttempt = serde_json::from_slice(&self.vault.open_record(
            &op.account_id,
            &purpose(&op.id),
            &record.encrypted_request,
        )?)?;
        if op.kind != TRANSFER_ACTION
            || op.result["messageId"] != attempt.message_id
            || op.result["transferId"] != attempt.transfer.transfer_id
            || op.result["action"] != action_name(attempt.action)
        {
            bail!(codes::TRANSFER_OPERATION_IDENTITY_CONFLICT);
        }
        Ok(attempt)
    }

    /// Accept or refuse the transfer in a message this account received.
    /// Returns at once; the daemon owns the single attempt, and a caller
    /// disconnecting never cancels or repeats it.
    pub async fn act_on_transfer(
        self: &Arc<Self>,
        account: &str,
        message: &str,
        expected_server_id: &str,
        action: TransferAction,
        key: &str,
    ) -> Result<Operation> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        if !exact_server(expected_server_id) || key.is_empty() || key.len() > 200 {
            bail!(codes::INVALID_TRANSFER_ACTION_REQUEST);
        }
        crate::source_message_id(message)?;
        // A replayed key answers at once, without waiting for a running attempt.
        let request_hash = hash(&(account, message, expected_server_id, action_name(action)))?;
        let (core, owned, replay) = (self.clone(), account.to_owned(), key.to_owned());
        let prior = blocking(move || {
            core.store
                .payment_action_by_key(&owned, &replay, &request_hash)
        });
        if let Some(prior) = prior.await? {
            return Ok(prior.operation);
        }
        let operation_guard = self.lock_operation(account, "transfer_action").await?;
        let guard = self.lock_account(account).await?;
        let (core, owned) = (self.clone(), account.to_owned());
        let (message, server, key) = (
            message.to_owned(),
            expected_server_id.to_owned(),
            key.to_owned(),
        );
        let (operation, created) = blocking(move || {
            let _guard = guard;
            core.admit_transfer_action(&owned, &message, &server, action, &key)
        })
        .await?;
        if created {
            let (core, account, id) = (self.clone(), account.to_owned(), operation.id.clone());
            tokio::spawn(async move {
                let outcome = core
                    .run_transfer_action(&account, &id, operation_guard)
                    .await;
                if outcome.is_err() {
                    let _ = core.hold_interrupted_transfer_action(&account, &id);
                }
            });
        }
        Ok(operation)
    }

    async fn run_transfer_action(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        operation_guard: impl Send + 'static,
    ) -> Result<Operation> {
        let guard = self.lock_account(account).await?;
        let (core, account, id) = (self.clone(), account.to_owned(), id.to_owned());
        blocking(move || {
            let _operation = operation_guard;
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            core.execute_transfer_action(&account, &id, |state, attempt, query_only| {
                permit.transfer(&core, &account, || {
                    if query_only {
                        core.native_request(&account, state, async |request| {
                            request.query_transfer(&attempt.transfer).await
                        })
                        .map(Remote::Query)
                    } else {
                        core.native_request(&account, state, async |request| {
                            request
                                .act_on_transfer(&attempt.transfer, attempt.action)
                                .await
                        })
                        .map(Remote::Action)
                    }
                })
            })
        })
        .await
    }

    fn admit_transfer_action(
        &self,
        account: &str,
        message: &str,
        server: &str,
        action: TransferAction,
        key: &str,
    ) -> Result<(Operation, bool)> {
        let request_hash = hash(&(account, message, server, action_name(action)))?;
        if let Some(prior) = self
            .store
            .payment_action_by_key(account, key, &request_hash)?
        {
            return Ok((prior.operation, false));
        }
        let state = self.account_state(account)?;
        let target = self.profile_reader(account)?.message(
            &crate::source_message_id(message)?,
            Some(&state.own_username),
        )?;
        if target.server_message_id.as_deref() != Some(server) {
            bail!(codes::TRANSFER_TARGET_CHANGED);
        }
        let peer = target
            .peer
            .clone()
            .filter(|peer| !peer.is_empty())
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        let fields = crate::payments::stored_transfer(&target)
            .filter(|_| target.outgoing != Some(true))
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        // A request names its receiver; a direct one may leave it empty.
        let for_us = fields.receiver == state.own_username
            || (fields.receiver.is_empty() && !peer.ends_with("@chatroom"));
        if !for_us || !matches!(fields.status, 0 | 1 | 7) || fields.payer == state.own_username {
            bail!(codes::TRANSFER_TARGET_UNAVAILABLE);
        }
        let saved = self
            .profile_reader(account)?
            .transfer_record(&fields.id)
            .ok()
            .flatten()
            .map(|record| record.status);
        let cipher = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let attempt = TransferAttempt {
            message_id: message.to_owned(),
            server_id: server.to_owned(),
            own_username: state.own_username.clone(),
            own_uin: state.uin,
            action,
            transfer: TransferRef {
                transfer_id: fields.id.clone(),
                invalid_time: u64::try_from(fields.invalid).unwrap_or(0),
                group: peer.ends_with("@chatroom").then(|| peer.clone()),
                attach: (!fields.attach.is_empty()).then(|| fields.attach.clone()),
            },
            authorization_generation: format!("{:x}", Sha256::digest(&cipher)),
            ownership_generation: self.ownership_generation.clone(),
            logout_epoch: self.store.runtime(account, "logout-epoch")?,
        };
        // Refuse here what the request builder would refuse after the claim.
        attempt
            .transfer
            .validate()
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        let settled = saved.is_some_and(|status| SETTLED.contains(&status));
        let (phase, status) = if settled {
            (PaymentPhase::Failed, "settled")
        } else {
            (PaymentPhase::Queued, "pending")
        };
        let op_state = if settled { "failed" } else { "queued" };
        if !settled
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
            bail!(codes::AUTH_REQUIRED);
        }
        let stamp = now();
        let op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.to_owned(),
            kind: TRANSFER_ACTION.into(),
            state: op_state.into(),
            result: json!({
                "messageId": message,
                "threadId": peer,
                "serverId": server,
                "transferId": fields.id,
                "action": action_name(action),
                "status": status,
                "remoteOutcome": "not_attempted",
            }),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        let sealed = self
            .vault
            .seal(account, &purpose(&op.id), &serde_json::to_vec(&attempt)?)?;
        let (record, created) = self.store.create_payment_action(
            &op,
            phase,
            key,
            &request_hash,
            &hash(&(account, &attempt.transfer.transfer_id))?,
            &sealed,
        )?;
        Ok((
            record.operation,
            created && record.phase == PaymentPhase::Queued,
        ))
    }

    /// Check the message, account and sign-in are those the action was
    /// admitted with, and return the account state to submit with.
    fn transfer_preflight(
        &self,
        account: &str,
        attempt: &TransferAttempt,
    ) -> Result<(AccountState, Vec<u8>)> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        let state = self.account_state(account)?;
        if state.own_username != attempt.own_username || state.uin != attempt.own_uin {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let target = self.profile_reader(account)?.message(
            &crate::source_message_id(&attempt.message_id)?,
            Some(&state.own_username),
        )?;
        let fields =
            crate::payments::stored_transfer(&target).context(codes::TRANSFER_TARGET_CHANGED)?;
        if target.server_message_id.as_deref() != Some(attempt.server_id.as_str())
            || fields.id != attempt.transfer.transfer_id
        {
            bail!(codes::TRANSFER_TARGET_CHANGED);
        }
        let cipher = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        if attempt.ownership_generation != self.ownership_generation
            || format!("{:x}", Sha256::digest(&cipher)) != attempt.authorization_generation
        {
            bail!(codes::AUTHORIZATION_GENERATION_CHANGED);
        }
        Ok((state, cipher))
    }

    fn execute_transfer_action<F>(
        &self,
        account: &str,
        id: &str,
        mut remote: F,
    ) -> Result<Operation>
    where
        F: FnMut(&mut AccountState, &TransferAttempt, bool) -> Result<Remote>,
    {
        let record = self.store.payment_action(account, id)?;
        if record.phase != PaymentPhase::Queued {
            return Ok(record.operation);
        }
        let attempt = self.transfer_attempt(&record)?;
        let mut op = record.operation;
        let (mut state, expected) = match self.transfer_preflight(account, &attempt) {
            Ok(value) => value,
            Err(error) => {
                settle(&mut op, "failed", "unavailable", "not_attempted");
                op.result["code"] = json!(wechat_error::ErrorCode::of(&error)
                    .map_or("transfer_preflight_failed", |code| code.as_str()));
                self.store
                    .save_payment_action_progress(&op, PaymentPhase::Failed, true)?;
                return Ok(op);
            }
        };
        let fence = self.session_fence(account)?;
        let desired = self.store.runtime(account, "desired")?;
        match self.store.claim_payment_action(
            account,
            id,
            &expected,
            attempt.logout_epoch.as_deref(),
            &self.ownership_generation,
        ) {
            Ok(true) => {}
            Ok(false) => return Ok(self.store.payment_action(account, id)?.operation),
            Err(_) => {
                settle(&mut op, "failed", "unavailable", "not_attempted");
                op.result["code"] = json!("authorization_generation_changed");
                self.store
                    .save_payment_action_progress(&op, PaymentPhase::Failed, true)?;
                return Ok(op);
            }
        }
        // The submitting phase is durable before this single call: any error
        // after it is an uncertain outcome, even if no bytes left.
        op.state = "running".into();
        op.result["remoteOutcome"] = json!("unknown");
        let reply = match remote(&mut state, &attempt, false) {
            Ok(Remote::Action(reply)) => Some(reply),
            _ => None,
        };
        let refused = reply
            .as_ref()
            .is_some_and(|reply| !reply.result.succeeded());
        if let Some(reply) = &reply {
            self.record_transfer_reply(&mut op, attempt.action, reply)?;
        }
        // Linux queries the transfer after a successful action; a lost reply
        // is settled by the same query when the status is clear.
        let query = if refused {
            None
        } else {
            match remote(&mut state, &attempt, true) {
                Ok(Remote::Query(query)) if query.succeeded() => Some(query),
                _ => None,
            }
        };
        // Save the session once, after both calls, so the query's cookie is kept.
        let installed = self
            .save_network_state(account, &state, &expected, &fence, desired.as_deref())
            .is_ok();
        op.result["authorizationSaved"] = json!(installed);
        if refused {
            op.updated_at = now();
            self.store
                .save_payment_action_progress(&op, PaymentPhase::Failed, true)?;
            return Ok(op);
        }
        self.finish_transfer_action(account, op, &attempt, reply.is_some(), query)
    }

    /// Save a definite reply: success, or a refusal that frees the transfer.
    fn record_transfer_reply(
        &self,
        op: &mut Operation,
        action: TransferAction,
        reply: &TransferActionReply,
    ) -> Result<()> {
        op.result["serviceCode"] = json!(reply.result.service_code);
        op.result["retcode"] = json!(reply.result.retcode);
        if !reply.result.error_message.is_empty() {
            op.result["errorMessage"] = json!(reply.result.error_message);
        }
        if reply.result.succeeded() {
            settle(op, "succeeded", done_status(action), "accepted");
            self.store
                .save_payment_action_progress(op, PaymentPhase::Succeeded, false)
        } else {
            settle(op, "failed", "refused_by_service", "rejected");
            self.store
                .save_payment_action_progress(op, PaymentPhase::Failed, true)
        }
    }

    fn finish_transfer_action(
        &self,
        account: &str,
        mut op: Operation,
        attempt: &TransferAttempt,
        answered: bool,
        query: Option<TransferQuery>,
    ) -> Result<Operation> {
        if let Some(query) = &query {
            op.result["transferStatus"] = json!(state_name(query.state));
            let thread = op.result["threadId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if let Err(error) = self.save_transfer_query(account, &op.id, &thread, attempt, query) {
                op.result["profileWrite"] = json!(wechat_error::ErrorCode::of(&error)
                    .map_or("transfer_status_unsaved", |code| code.as_str()));
            }
        }
        if answered {
            op.updated_at = now();
            self.store
                .save_payment_action_progress(&op, PaymentPhase::Succeeded, false)?;
            return Ok(op);
        }
        op.result["code"] = json!("transfer_outcome_unknown");
        match query.map(|query| query.state) {
            Some(state) if carried_out(attempt.action, state) => {
                settle(
                    &mut op,
                    "succeeded",
                    done_status(attempt.action),
                    "confirmed_by_query",
                );
                self.store
                    .save_payment_action_progress(&op, PaymentPhase::Succeeded, false)?;
            }
            // Settled some other way: this action can no longer take effect.
            Some(
                state @ (TransferState::Accepted
                | TransferState::AcceptedDelayed
                | TransferState::Refused
                | TransferState::Expired
                | TransferState::Closed),
            ) => {
                settle(&mut op, "failed", state_name(state), "not_carried_out");
                self.store
                    .save_payment_action_progress(&op, PaymentPhase::Failed, false)?;
            }
            _ => {
                settle(&mut op, "needs_review", "needs_review", "unknown");
                self.store
                    .save_payment_action_progress(&op, PaymentPhase::NeedsReview, false)?;
            }
        }
        Ok(op)
    }

    /// Save a queried status as the official client does.
    fn save_transfer_query(
        &self,
        account: &str,
        id: &str,
        thread: &str,
        attempt: &TransferAttempt,
        query: &TransferQuery,
    ) -> Result<()> {
        if query.state == TransferState::Unknown {
            return Ok(());
        }
        let intent = purpose(id);
        self.ensure_request_database(account, &intent)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let update = wechat_profile::TransferQueryUpdate {
            status: query.state.pay_sub_type(),
            modified_time: i64::try_from(query.modified_at).unwrap_or(0),
            updated_time: chrono::Utc::now().timestamp(),
            delay_confirm_flag: i64::from(query.delay_confirm_flag),
        };
        let transfer = &attempt.transfer.transfer_id;
        let options = self.write_options(account, &intent)?;
        let mut saved =
            wechat_profile::apply_transfer_query(&location, &keys, transfer, update, &options)?;
        if saved.is_none() {
            // As the official client does, record a transfer that has no row
            // yet from its saved messages, then save the queried status.
            let chats = [thread.to_owned()];
            let own = &attempt.own_username;
            if self
                .recover_transfer(account, transfer, &chats, own, &intent)?
                .is_some()
            {
                saved = wechat_profile::apply_transfer_query(
                    &location, &keys, transfer, update, &options,
                )?;
            }
        }
        if let Some(saved) = saved {
            self.announce_transfer(
                account,
                &saved,
                None,
                &attempt.own_username,
                &intent,
                "transfer_action",
            )?;
        }
        Ok(())
    }

    fn hold_interrupted_transfer_action(&self, account: &str, id: &str) -> Result<()> {
        let record = self.store.payment_action(account, id)?;
        let mut op = record.operation;
        let (phase, release) = match record.phase {
            PaymentPhase::Queued => {
                settle(&mut op, "failed", "unavailable", "not_attempted");
                (PaymentPhase::Failed, true)
            }
            PaymentPhase::Submitting => {
                settle(&mut op, "needs_review", "needs_review", "unknown");
                (PaymentPhase::NeedsReview, false)
            }
            _ => return Ok(()),
        };
        op.result["code"] = json!("operation_interrupted");
        self.store.save_payment_action_progress(&op, phase, release)
    }
}

/// What one network call returned.
enum Remote {
    Action(TransferActionReply),
    Query(TransferQuery),
}

#[cfg(test)]
#[path = "transfer_actions_tests.rs"]
mod tests;
