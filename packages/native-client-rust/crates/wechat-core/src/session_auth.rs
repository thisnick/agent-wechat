use super::*;
use std::{future::Future, task::Poll};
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

    /// Name what ended the session under a request that failed: the daemon
    /// stopping, a sign-out, a disconnect or a new session. An answer from
    /// WeChat and an error that has a code stay as they are. These codes tell
    /// the caller to send the request again, so a request that may have reached
    /// WeChat gets one only when it is `repeatable`.
    pub(crate) fn interrupted_request_error(
        &self,
        account: &str,
        fence: &SessionFence,
        desired: Option<&[u8]>,
        repeatable: bool,
        error: anyhow::Error,
    ) -> anyhow::Error {
        if wechat_protocol::ServiceRejected::find(&error).is_some()
            || wechat_error::ErrorCode::of(&error).is_some()
            || !(repeatable || error.is::<wechat_protocol::NativeRequestNotSubmitted>())
        {
            return error;
        }
        if self.stopping.load(Ordering::Acquire) {
            return error.context(codes::SERVICE_STOPPING);
        }
        match self.store.runtime(account, "logged-out") {
            Ok(Some(_)) => error.context(codes::AUTH_REQUIRED),
            // Its connection was closed for a new one, even if the account is
            // back in the same session by now.
            _ if wechat_protocol::AccountInterrupted::find(&error).is_some()
                || self.session_state(account, fence).is_err()
                || !matches!(
                    self.store.runtime(account, "desired"),
                    Ok(now) if now.as_deref() == desired
                ) =>
            {
                error.context(codes::SESSION_SUPERSEDED)
            }
            _ => error,
        }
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
        self.fenced_request(account, source, true, request).await
    }

    /// [`Core::session_request`] for the push session. It lasts as long as
    /// its connection, and new keys only make it reconnect, so a scheduled
    /// renewal doesn't wait for it.
    pub(crate) async fn push_session_request<T, F, Fut>(
        self: &Arc<Self>,
        account: &str,
        request: F,
    ) -> Result<T>
    where
        F: FnOnce(SessionFence) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.fenced_request(account, "push", false, request).await
    }

    /// Run `request` on the current session. A request `counted` holds a
    /// scheduled renewal off until this future ends, so blocking work it
    /// leaves running after its caller drops it is no longer counted.
    async fn fenced_request<T, F, Fut>(
        self: &Arc<Self>,
        account: &str,
        source: &str,
        counted: bool,
        request: F,
    ) -> Result<T>
    where
        F: FnOnce(SessionFence) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let (fence, _under_way) = {
            let _guard = self.lock_account(account).await?;
            let fence = self.session_fence(account)?;
            (
                fence,
                counted.then(|| self.session_renewal.request_started(account)),
            )
        };
        match request(fence.clone()).await {
            Err(error) if authentication_required(&error) => {
                let logged_out = self
                    .logout_rejected_session(account, &fence, &error, source)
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

    /// Ask WeChat once for a new session with the saved credentials. WeChat
    /// answers `-13` both when a session lapsed and when another device took
    /// the account over; it accepts the renewal only in the first case, and
    /// refusing it does not disturb the other device. The caller holds the
    /// account lock, so one rejected session is renewed at most once. A session
    /// that a renewal produced is not renewed again for the kind of request
    /// that was rejected until that kind has been accepted, so a session or a
    /// service WeChat keeps rejecting ends in a sign-out, not in repeated
    /// renewals. Other kinds of request may still renew it when it lapses.
    /// `source` is the kind of request WeChat rejected, or `None` for a
    /// scheduled renewal of a session nothing has rejected.
    async fn renew_session_once(
        &self,
        account: &str,
        fence: &SessionFence,
        source: Option<&str>,
    ) -> Renewal {
        let unproven = self.renewed_sessions.lock().is_ok_and(|renewed| {
            renewed.get(account).is_some_and(|session| {
                session.authorization == fence.authorization
                    && source.is_some_and(|source| session.unproven.contains(source))
            })
        });
        if unproven {
            return Renewal::ended(RenewalOutcome::AlreadyRenewed);
        }
        let renewed = async {
            let state = self.session_state(account, fence)?;
            let upstream = self.account_upstream(account)?;
            let computer_name = self.computer_name();
            let state = blocking(move || upstream.renew_session(&state, &computer_name)).await?;
            let renewed = authorization(&state)?;
            // A reply that changes no key leaves the rejected session in place.
            anyhow::ensure!(renewed != fence.authorization, "renewal changed nothing");
            self.save_state(account, &state)?;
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
                    unproven.extend(source.map(str::to_owned));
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
                        code: None,
                        renewal: None,
                        service_code: source.map(|_| Some(-13)),
                        source: source.map(str::to_owned),
                        state: ConnectionState::Renewed,
                    },
                );
                // The next scheduled renewal counts from this new session.
                let _ = self.note_session_issued(account);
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
    pub(crate) fn logout_local(&self, account: &str) -> Result<()> {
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

    /// Sign the account out on this daemon only, then wait up to `wait` for
    /// work that began before it: that can still be saving to the profile. The
    /// sign-out has taken effect when this returns `Ok`. `Ok(false)` means that
    /// the wait was too short and such work can still be running; a request
    /// already sent to WeChat can hold it up.
    ///
    /// `signed_out` runs as soon as the sign-out has taken effect, also when
    /// the caller stops waiting.
    pub async fn logout_local_and_wait(
        self: &Arc<Self>,
        account: &str,
        wait: Duration,
        signed_out: impl FnOnce() + Send + 'static,
    ) -> Result<bool> {
        let core = self.clone();
        let account = account.to_owned();
        // Looked up first: once signed out, the account can be removed.
        let gate = crate::blocking({
            let (core, account) = (core.clone(), account.clone());
            move || core.gate(&account)
        })
        .await?;
        // Join the lock's queue before signing out, so that a sign-in that
        // follows the sign-out can't take the lock ahead of this wait.
        let mut lock = std::pin::pin!(gate.lock());
        let taken = std::future::poll_fn(|cx| Poll::Ready(lock.as_mut().poll(cx))).await;
        crate::blocking(move || core.logout_local(&account).map(|()| signed_out())).await?;
        Ok(match taken {
            Poll::Ready(_unlocks_here) => true,
            Poll::Pending => tokio::time::timeout(wait, lock).await.is_ok(),
        })
    }

    async fn logout_rejected_session(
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
            code: None,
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

#[path = "session_renewal.rs"]
mod session_renewal;
pub(crate) use session_renewal::{SessionRenewal, WorkerRenewal};

#[cfg(test)]
#[path = "session_auth_tests.rs"]
mod tests;
