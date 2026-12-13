//! Accepting or refusing a received transfer, as the official Linux client
//! does: ask WeChat for the transfer's status, send the action once if it is
//! still pending, then ask again and save the status in `transferTable`.
//!
//! Nothing is kept in the sidecar. WeChat settles a transfer once, so a second
//! request can't move money twice; the first status check also stops a repeat
//! when an earlier action whose reply was lost took effect. The action itself
//! is never retried. One transfer action runs at a time per account.
use super::*;
use crate::{TransferActionOutcome, TransferActionResult, TransferRefusal, TransferStatus};
use wechat_error::codes;
use wechat_protocol::payments::{
    TransferAction, TransferActionReply, TransferQuery, TransferRef, TransferState,
};

/// The `retcode` WeChat Pay returns when the account can't receive money
/// before completing real-name verification (seen live on 2026-12-08).
const RETCODE_REAL_NAME_REQUIRED: &str = "268475603";

fn refusal(retcode: &str) -> TransferRefusal {
    if retcode == RETCODE_REAL_NAME_REQUIRED {
        TransferRefusal::RealNameRequired
    } else {
        TransferRefusal::Other
    }
}

/// A received transfer resolved from its message, ready to send.
struct Target {
    message_id: String,
    thread: String,
    own: String,
    transfer: TransferRef,
}

/// One network call of an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Query,
    Act,
}

/// What one network call returned.
enum Remote {
    Query(TransferQuery),
    Action(TransferActionReply),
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
fn status(state: TransferState) -> TransferStatus {
    match state {
        TransferState::Pending => TransferStatus::Pending,
        TransferState::Accepted => TransferStatus::Accepted,
        TransferState::Refused => TransferStatus::Rejected,
        TransferState::Expired => TransferStatus::Expired,
        TransferState::AcceptedDelayed => TransferStatus::AcceptedDelayed,
        TransferState::Closed | TransferState::Unknown => TransferStatus::Unknown,
    }
}
fn answered(remote: Result<Remote>) -> Option<TransferQuery> {
    match remote {
        Ok(Remote::Query(query)) if query.succeeded() => Some(query),
        _ => None,
    }
}
/// The first check's status. A local error keeps its code; a refused check or
/// one naming no status known to us means nothing can be sent.
fn first_status(remote: Result<Remote>) -> Result<TransferQuery> {
    let query = match remote? {
        Remote::Query(query) => query,
        Remote::Action(_) => bail!(codes::TRANSFER_STATUS_UNAVAILABLE),
    };
    if !query.succeeded() || query.state == TransferState::Unknown {
        bail!(codes::TRANSFER_STATUS_UNAVAILABLE);
    }
    Ok(query)
}

impl Core {
    /// Accept or refuse the transfer in a message this account received. The
    /// action is sent at most once, and only while WeChat reports the transfer
    /// pending. See [`TransferActionResult`] for how it can end.
    pub async fn act_on_transfer(
        self: &Arc<Self>,
        account: &str,
        message: &str,
        action: TransferAction,
    ) -> Result<TransferActionResult> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        crate::source_message_id(message)?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        let turn = self.lock_operation(account, "transfer_action").await?;
        let guard = self.lock_account(account).await?;
        let (core, account) = (self.clone(), account.to_owned());
        let message = message.to_owned();
        // The turn moves into the blocking work, so a caller that goes away
        // can't start another action while this one is still on the network.
        blocking(move || {
            let _turn = turn;
            let target = core.resolve_transfer(&account, &message)?;
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            core.run_transfer_action(&account, &target, action, |state, call| {
                permit.transfer(&core, &account, || match call {
                    Call::Query => core
                        .native_request(&account, state, async |request| {
                            request.query_transfer(&target.transfer).await
                        })
                        .map(Remote::Query),
                    Call::Act => core
                        .native_request(&account, state, async |request| {
                            request.act_on_transfer(&target.transfer, action).await
                        })
                        .map(Remote::Action),
                })
            })
        })
        .await
    }

    /// Check the message is a pending transfer this account received, and
    /// build what WeChat needs from its `<wcpayinfo>`.
    fn resolve_transfer(&self, account: &str, message: &str) -> Result<Target> {
        let own = self.account_state(account)?.own_username.clone();
        let target = self
            .profile_reader(account)?
            .message(&crate::source_message_id(message)?, Some(&own))?;
        let thread = target
            .peer
            .clone()
            .filter(|peer| !peer.is_empty())
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        let fields = crate::payments::stored_transfer(&target)
            .filter(|_| target.outgoing != Some(true))
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        // A request names its receiver; a direct one may leave it empty.
        let group = thread.ends_with("@chatroom");
        let for_us = fields.receiver == own || (fields.receiver.is_empty() && !group);
        if !for_us || !matches!(fields.status, 0 | 1 | 7) || fields.payer == own {
            bail!(codes::TRANSFER_TARGET_UNAVAILABLE);
        }
        let transfer = TransferRef {
            transfer_id: fields.id,
            invalid_time: u64::try_from(fields.invalid).unwrap_or(0),
            chat: thread.clone(),
            attach: (!fields.attach.is_empty()).then_some(fields.attach),
        };
        // Refuse here what the request builder would refuse.
        transfer
            .validate()
            .context(codes::TRANSFER_TARGET_UNAVAILABLE)?;
        Ok(Target {
            message_id: message.to_owned(),
            thread,
            own,
            transfer,
        })
    }

    /// Run the calls, then keep the session WeChat returned, once.
    fn run_transfer_action<F>(
        &self,
        account: &str,
        target: &Target,
        action: TransferAction,
        mut remote: F,
    ) -> Result<TransferActionResult>
    where
        F: FnMut(&mut AccountState, Call) -> Result<Remote>,
    {
        let mut state = self.account_state(account)?;
        if state.own_username != target.own {
            bail!(codes::ACCOUNT_IDENTITY_MISMATCH);
        }
        let expected = self
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let fence = self.session_fence(account)?;
        let desired = self.store.runtime(account, "desired")?;
        let result = self.transfer_steps(account, target, action, &mut |call| {
            remote(&mut state, call)
        });
        let _ = self.save_network_state(account, &state, &expected, &fence, desired.as_deref());
        result
    }

    /// Check, act once, check again.
    fn transfer_steps(
        &self,
        account: &str,
        target: &Target,
        action: TransferAction,
        remote: &mut dyn FnMut(Call) -> Result<Remote>,
    ) -> Result<TransferActionResult> {
        let mut result = TransferActionResult {
            message_id: target.message_id.clone(),
            outcome: TransferActionOutcome::Unknown,
            sent: false,
            transfer_status: None,
            refusal: None,
            service_code: None,
            retcode: None,
            error_message: None,
        };
        let before = first_status(remote(Call::Query))?;
        if before.state != TransferState::Pending {
            self.save_transfer_status(account, target, &before);
            result.outcome = TransferActionOutcome::Settled;
            result.transfer_status = Some(status(before.state));
            return Ok(result);
        }
        result.sent = true;
        let replied = match remote(Call::Act) {
            Ok(Remote::Action(reply)) if !reply.result.succeeded() => {
                result.outcome = TransferActionOutcome::Refused;
                result.refusal = Some(refusal(&reply.result.retcode));
                result.service_code = Some(reply.result.service_code).filter(|code| *code != 0);
                result.retcode = Some(reply.result.retcode);
                result.error_message =
                    Some(reply.result.error_message).filter(|text| !text.is_empty());
                result.transfer_status = Some(TransferStatus::Pending);
                return Ok(result);
            }
            Ok(Remote::Action(_)) => true,
            // Any error after sending may hide an action WeChat carried out.
            _ => false,
        };
        let after = answered(remote(Call::Query));
        if let Some(after) = &after {
            self.save_transfer_status(account, target, after);
            result.transfer_status = Some(status(after.state));
        }
        result.outcome = match after.map(|after| after.state) {
            _ if replied => TransferActionOutcome::Done,
            Some(state) if carried_out(action, state) => TransferActionOutcome::Done,
            Some(TransferState::Pending | TransferState::Unknown) | None => {
                TransferActionOutcome::Unknown
            }
            Some(_) => TransferActionOutcome::Settled,
        };
        Ok(result)
    }

    /// Save a queried status as the official client does, recording the
    /// transfer from its saved messages first when it has no row. A failed
    /// write only leaves the saved status older; WeChat's later updates and
    /// the next query correct it.
    fn save_transfer_status(&self, account: &str, target: &Target, query: &TransferQuery) {
        if query.state == TransferState::Unknown {
            return;
        }
        let _ = self.write_transfer_status(account, target, query);
    }

    fn write_transfer_status(
        &self,
        account: &str,
        target: &Target,
        query: &TransferQuery,
    ) -> Result<()> {
        let intent = format!("transfer-status:{}", target.message_id);
        self.ensure_request_database(account, &intent)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let update = wechat_profile::TransferQueryUpdate {
            status: query.state.pay_sub_type(),
            modified_time: i64::try_from(query.modified_at).unwrap_or(0),
            updated_time: chrono::Utc::now().timestamp(),
            delay_confirm_flag: i64::from(query.delay_confirm_flag),
        };
        let transfer = &target.transfer.transfer_id;
        let options = self.write_options(account, &intent)?;
        let mut saved =
            wechat_profile::apply_transfer_query(&location, &keys, transfer, update, &options)?;
        if saved.is_none() {
            let chats = [target.thread.clone()];
            if self
                .recover_transfer(account, transfer, &chats, &target.own, &intent)?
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
                &target.own,
                &intent,
                "transfer_action",
            )?;
        }
        Ok(())
    }
}

#[path = "red_packet_actions.rs"]
mod red_packet_actions;

#[cfg(test)]
#[path = "transfer_actions_tests.rs"]
mod tests;
