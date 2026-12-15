use super::*;
use std::future::Future;
use wechat_error::codes;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SessionFence {
    pub(crate) authorization: [u8; 32],
    pub(crate) logout_epoch: Option<Vec<u8>>,
}

use crate::{AccountConnectionEvent, ConnectionState, RenewalOutcome, RenewalReport};

/// A session a renewal produced, kept until it is shown to work.
pub(crate) struct RenewedSession {
    authorization: [u8; 32],
    /// The kinds of request whose rejection led to this session and that have
    /// not been accepted on it yet.
    unproven: std::collections::BTreeSet<String>,
    /// Whether any request has been accepted on this session. Until one has,
    /// `unproven` is carried into the next renewal, so two services that both
    /// keep rejecting cannot renew in turns. After one has, the session
    /// worked, and a kind nobody repeated is dropped at the next renewal.
    accepted: bool,
}

struct Renewal {
    outcome: RenewalOutcome,
    /// The code WeChat answered the renewal with, when it rejected it.
    service_code: Option<i32>,
}

impl Renewal {
    fn ended(outcome: RenewalOutcome) -> Self {
        Self {
            outcome,
            service_code: None,
        }
    }
}

pub(crate) fn authentication_required(error: &anyhow::Error) -> bool {
    auth_rejected(error) || codes::AUTH_REQUIRED.is_in(error)
}

impl Core {
    pub(crate) fn session_fence(&self, account: &str) -> Result<SessionFence> {
        Ok(SessionFence {
            authorization: authorization(&self.account_state(account)?)?,
            logout_epoch: self.store.runtime(account, "logout-epoch")?,
        })
    }

    pub(crate) fn session_state(
        &self,
        account: &str,
        fence: &SessionFence,
    ) -> Result<AccountState> {
        let state = self.account_state(account)?;
        if self.store.runtime(account, "logout-epoch")? != fence.logout_epoch
            || authorization(&state)? != fence.authorization
        {
            bail!(codes::SESSION_SUPERSEDED);
        }
        Ok(state)
    }

    /// Commit a response only to the exact credential state that issued it.
    pub(crate) fn save_network_state(
        &self,
        account: &str,
        state: &AccountState,
        expected: &[u8],
        fence: &SessionFence,
        desired: Option<&[u8]>,
    ) -> Result<()> {
        let current = self.session_state(account, fence)?;
        self.check_state_profile(account, state)?;
        if let Some(accepted) = self.persisted_native_state(account, state)? {
            anyhow::ensure!(
                self.store.runtime(account, "desired")?.as_deref() == desired,
                codes::SESSION_SUPERSEDED
            );
            self.bind_call_authorization(account, &accepted)?;
            let _ = self.project_saved_login(account, &accepted);
            return Ok(());
        }
        // Concurrent requests may reseal identical credentials with a new nonce.
        // Preserve that stored record when the returned state already matches it.
        // A changed cookie or credential still requires the original CAS below.
        let current_bytes = zeroize::Zeroizing::new(serde_json::to_vec(&current)?);
        let returned_bytes = zeroize::Zeroizing::new(serde_json::to_vec(state)?);
        if current_bytes.as_slice() == returned_bytes.as_slice()
            && self.store.runtime(account, "account-state")?.as_deref() != Some(expected)
        {
            anyhow::ensure!(
                self.store.runtime(account, "desired")?.as_deref() == desired,
                codes::SESSION_SUPERSEDED
            );
            return Ok(());
        }
        let sealed = self.vault.seal(account, "account-state", &returned_bytes)?;

        self.prepare_call_authorization(account, state)?;
        self.store.save_network_authorization(
            account,
            &sealed,
            expected,
            fence.logout_epoch.as_deref(),
            desired,
        )?;

        self.bind_call_authorization(account, state)?;
        let _ = self.project_saved_login(account, state);
        Ok(())
    }

    pub(crate) async fn session_request<T, F, Fut>(
        self: &Arc<Self>,
        account: &str,
        source: &str,
        request: F,
    ) -> Result<T>
    where
        F: FnOnce(SessionFence) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let fence = {
            let _guard = self.lock_account(account).await?;
            self.session_fence(account)?
        };
        match request(fence.clone()).await {
            Err(error) if authentication_required(&error) => {
                let logged_out = self
                    .recover_or_logout_rejected_session(account, &fence, &error, source)
                    .await?;
                if logged_out || self.store.runtime(account, "logged-out")?.is_some() {
                    Err(error.context(codes::AUTH_REQUIRED))
                } else {
                    // Also the result after a renewal: the caller's session was
                    // replaced, so it runs again on the renewed one.
                    bail!(codes::SESSION_SUPERSEDED)
                }
            }
            Ok(value) => {
                self.session_accepted(account, &fence, source);
                Ok(value)
            }
            result => result,
        }
    }

    /// A `source` request succeeded on this session. If the session came from
    /// a renewal after a rejected `source` request, the renewal worked for that
    /// kind of request, so a later rejection of it may be renewed again.
    pub(crate) fn session_accepted(&self, account: &str, fence: &SessionFence, source: &str) {
        if let Ok(mut renewed) = self.renewed_sessions.lock() {
            let proven = renewed.get_mut(account).is_some_and(|session| {
                if session.authorization != fence.authorization {
                    return false;
                }
                session.accepted = true;
                session.unproven.remove(source);
                session.unproven.is_empty()
            });
            if proven {
                renewed.remove(account);
            }
        }
    }

    pub(super) fn record_session_renewed_at(&self, account: &str, at: i64) -> Result<()> {
        self.store
            .put_runtime(account, "last-session-renew-at", at.to_string().as_bytes())
    }

    pub(super) fn last_session_renew_at(&self, account: &str) -> Result<Option<i64>> {
        self.store
            .runtime(account, "last-session-renew-at")?
            .map(|bytes| Ok(std::str::from_utf8(&bytes)?.parse()?))
            .transpose()
    }

    pub(super) async fn maybe_proactive_renew_session(
        &self,
        account: &str,
        last_renewal: &mut Option<i64>,
    ) -> Result<()> {
        let interval = std::env::var("AGENT_WECHAT_PROACTIVE_RENEW_SECS")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(24 * 60 * 60);
        // Idle worker passes use the cached timestamp. At the deadline, recheck
        // under the account lock in case a login or a rejection renewed it.
        let now = wechat_store::unix_seconds();
        if interval <= 0 || last_renewal.is_some_and(|last| now.saturating_sub(last) < interval) {
            return Ok(());
        }
        let outcome = self.renew_if_due(account, now, interval).await;
        *last_renewal = self.last_session_renew_at(account)?;
        outcome.map(|_| ())
    }

    async fn renew_if_due(&self, account: &str, now: i64, interval: i64) -> Result<bool> {
        if interval <= 0 {
            return Ok(false);
        }
        let _guard = self.lock_account(account).await?;
        if self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
            || self.store.runtime(account, "logged-out")?.is_some()
        {
            return Ok(false);
        }
        // Start the clock on first observation of an existing login.
        let Some(last) = self.last_session_renew_at(account)? else {
            self.record_session_renewed_at(account, now)?;
            return Ok(false);
        };
        if now.saturating_sub(last) < interval {
            return Ok(false);
        }
        let fence = self.session_fence(account)?;
        if self
            .session_state(account, &fence)?
            .auto_auth_key
            .is_empty()
        {
            self.record_session_renewed_at(account, now)?;
            return Ok(false);
        }
        let renewal = self.renew_session_once(account, &fence, None).await;
        if renewal.outcome == RenewalOutcome::Accepted {
            self.record_session_renewed_at(account, now)?;
            return Ok(true);
        }
        if self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
            || self.session_fence(account)? != fence
        {
            return Ok(false);
        }
        if renewal.outcome == RenewalOutcome::Rejected {
            self.logout_local(account)?;
            self.store.append_event(
                account,
                &AccountConnectionEvent {
                    authentication: Some("logged_out".into()),
                    renewal: Some(RenewalReport {
                        outcome: renewal.outcome,
                        service_code: renewal.service_code,
                    }),
                    service_code: Some(renewal.service_code),
                    source: Some("proactive".into()),
                    state: ConnectionState::AuthRequired,
                },
            )?;
            bail!(codes::AUTH_REQUIRED);
        }
        // A transport failure does not invalidate a working session.
        self.record_session_renewed_at(account, now.saturating_sub(interval).saturating_add(600))?;
        bail!("proactive session renewal failed: {:?}", renewal.outcome)
    }

    /// Ask WeChat once for a new session with the saved credentials. WeChat
    /// answers `-13` both when a session lapsed and when another device took
    /// the account over; it accepts the renewal only in the first case, and
    /// refusing it does not disturb the other device. The caller holds the
    /// account lock, so one rejected session is renewed at most once. A session
    /// that a renewal produced is not renewed again for the kind of request
    /// that was rejected until that kind has been accepted, so a session or a
    /// service WeChat keeps rejecting ends in a sign-out, not in repeated
    /// renewals. Other kinds of request may still renew it when it lapses.
    async fn renew_session_once(
        &self,
        account: &str,
        fence: &SessionFence,
        source: Option<&str>,
    ) -> Renewal {
        let unproven = self.renewed_sessions.lock().is_ok_and(|renewed| {
            renewed.get(account).is_some_and(|session| {
                session.authorization == fence.authorization
                    && source.is_some_and(|s| session.unproven.contains(s))
            })
        });
        if unproven {
            return Renewal::ended(RenewalOutcome::AlreadyRenewed);
        }
        let renewed = async {
            let state = self.session_state(account, fence)?;
            let expected = self
                .store
                .runtime(account, "account-state")?
                .context(codes::AUTH_REQUIRED)?;
            let upstream = self.account_upstream(account)?;
            let state = blocking(move || upstream.renew_session(&state, "agent-wechat")).await?;
            let renewed = authorization(&state)?;
            // A reply that changes no key leaves the rejected session in place.
            anyhow::ensure!(renewed != fence.authorization, "renewal changed nothing");
            if self.upstream.uses_account_owner() {
                self.save_state(account, &state)?;
            } else {
                self.save_network_state(account, &state, &expected, fence, Some(b"connected"))?;
            }
            Ok(renewed)
        }
        .await;
        match renewed {
            Ok(authorization) => {
                if let Ok(mut renewed) = self.renewed_sessions.lock() {
                    let mut unproven = renewed
                        .remove(account)
                        .filter(|session| {
                            session.authorization == fence.authorization && !session.accepted
                        })
                        .map(|session| session.unproven)
                        .unwrap_or_default();
                    if let Some(source) = source {
                        unproven.insert(source.to_owned());
                    }
                    let session = RenewedSession {
                        authorization,
                        unproven,
                        accepted: false,
                    };
                    renewed.insert(account.to_owned(), session);
                }
                let _ = self.store.append_event(
                    account,
                    &AccountConnectionEvent {
                        authentication: None,
                        renewal: None,
                        service_code: source.map(|_| Some(-13)),
                        source: source.map(str::to_owned),
                        state: ConnectionState::Renewed,
                    },
                );
                Renewal::ended(RenewalOutcome::Accepted)
            }
            Err(error) => match wechat_protocol::ServiceRejected::find(&error) {
                Some(rejected) => Renewal {
                    outcome: RenewalOutcome::Rejected,
                    service_code: Some(rejected.code),
                },
                None if error
                    .downcast_ref::<wechat_protocol::NativeRequestNotSubmitted>()
                    .is_some() =>
                {
                    Renewal::ended(RenewalOutcome::NotSent)
                }
                None => Renewal::ended(RenewalOutcome::Failed),
            },
        }
    }

    /// Sign the account out on this daemon only. The saved credentials, the
    /// profile and the history stay, and WeChat is not told.
    pub fn logout_local(&self, account: &str) -> Result<()> {
        self.sticker_metadata.invalidate_account(account);
        self.disconnect(account)?;
        let stamp = now();
        let mut op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: "logout".into(),
            state: "queued".into(),
            result: json!({"remoteOutcome":"not_attempted","localCommitted":true}),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        self.store
            .begin_logout(&op, uuid::Uuid::new_v4().as_bytes())?;
        op.state = "succeeded".into();
        self.store.finish_logout(&op)
    }

    async fn recover_or_logout_rejected_session(
        &self,
        account: &str,
        fence: &SessionFence,
        error: &anyhow::Error,
        source: &str,
    ) -> Result<bool> {
        if !authentication_required(error) {
            return Ok(false);
        }
        let _guard = self.lock_account(account).await?;
        // Network responses can arrive after logout, disconnect or a new login.
        // Only the still-current rejected session may install a logout fence.
        if self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
            || self.session_fence(account).ok().as_ref() != Some(fence)
        {
            return Ok(false);
        }
        // Only a rejection from WeChat is renewed. A local `auth_required`
        // means no usable session was there to renew.
        let renewal = if auth_rejected(error) {
            let renewal = self.renew_session_once(account, fence, Some(source)).await;
            if renewal.outcome == RenewalOutcome::Accepted {
                self.record_session_renewed_at(account, wechat_store::unix_seconds())?;
            }
            // The lock was held, but disconnect, logout and login do not take
            // it: after the renewal's round trip, sign out only if this is
            // still the connected, current session. A renewal that was never
            // sent is not evidence either way, so the caller just fails.
            if matches!(
                renewal.outcome,
                RenewalOutcome::Accepted | RenewalOutcome::NotSent
            ) || self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
                || self.session_fence(account).ok().as_ref() != Some(fence)
            {
                return Ok(false);
            }
            Some(renewal)
        } else {
            None
        };
        self.logout_local(account)?;
        let event = AccountConnectionEvent {
            authentication: Some("logged_out".into()),
            renewal: renewal.map(|renewal| RenewalReport {
                outcome: renewal.outcome,
                service_code: renewal.service_code,
            }),
            service_code: Some(auth_rejected(error).then_some(-13)),
            source: Some(source.to_owned()),
            state: ConnectionState::AuthRequired,
        };
        self.store.append_event(account, &event)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "session_auth_tests.rs"]
mod tests;
