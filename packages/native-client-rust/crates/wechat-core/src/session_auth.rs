use super::*;
use std::future::Future;
use wechat_error::codes;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SessionFence {
    pub(crate) authorization: [u8; 32],
    pub(crate) logout_epoch: Option<Vec<u8>>,
}

/// How the one renewal attempt after a rejected session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum RenewalOutcome {
    /// WeChat issued a new session.
    Accepted,
    /// WeChat answered the renewal with a service code, such as `-100` after
    /// another device took the account over.
    Rejected,
    /// The renewal did not complete, or its result could not be saved.
    Failed,
    /// The rejected session came from a renewal and was never accepted.
    AlreadyRenewed,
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
                self.session_accepted(account, &fence);
                Ok(value)
            }
            result => result,
        }
    }

    /// A request succeeded on this session, so a later rejection of it may be
    /// renewed again.
    fn session_accepted(&self, account: &str, fence: &SessionFence) {
        if let Ok(mut renewed) = self.renewed_sessions.lock() {
            if renewed.get(account) == Some(&fence.authorization) {
                renewed.remove(account);
            }
        }
    }

    /// Ask WeChat once for a new session with the saved credentials. WeChat
    /// answers `-13` both when a session lapsed and when another device took
    /// the account over; it accepts the renewal only in the first case, and
    /// refusing it does not disturb the other device. The caller holds the
    /// account lock, so one rejected session is renewed at most once. A session
    /// that a renewal produced is not renewed again until a request has been
    /// accepted on it, so a session WeChat keeps rejecting ends in a sign-out.
    async fn renew_rejected_session(
        &self,
        account: &str,
        fence: &SessionFence,
        source: &str,
    ) -> Renewal {
        let unproven = self
            .renewed_sessions
            .lock()
            .is_ok_and(|renewed| renewed.get(account) == Some(&fence.authorization));
        if unproven {
            return Renewal::ended(RenewalOutcome::AlreadyRenewed);
        }
        let renewed = async {
            let state = self.session_state(account, fence)?;
            let upstream = self.account_upstream(account)?;
            let state = blocking(move || upstream.renew_session(&state, "agent-wechat")).await?;
            self.save_state(account, &state)?;
            authorization(&state)
        }
        .await;
        match renewed {
            Ok(authorization) => {
                if let Ok(mut renewed) = self.renewed_sessions.lock() {
                    renewed.insert(account.to_owned(), authorization);
                }
                let _ = self.store.append_event(
                    account,
                    "account.connection",
                    &json!({"state":"renewed","source":source,"serviceCode":-13}),
                );
                Renewal::ended(RenewalOutcome::Accepted)
            }
            Err(error) => match wechat_protocol::ServiceRejected::find(&error) {
                Some(rejected) => Renewal {
                    outcome: RenewalOutcome::Rejected,
                    service_code: Some(rejected.code),
                },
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
            let renewal = self.renew_rejected_session(account, fence, source).await;
            if renewal.outcome == RenewalOutcome::Accepted {
                return Ok(false);
            }
            Some(renewal)
        } else {
            None
        };
        self.logout_local(account)?;
        let mut event = json!({"state":"auth_required","source":source,
            "serviceCode":if auth_rejected(error) { Some(-13) } else { None },
            "authentication":"logged_out"});
        if let Some(renewal) = renewal {
            event["renewal"] =
                json!({"outcome":renewal.outcome,"serviceCode":renewal.service_code});
        }
        self.store
            .append_event(account, "account.connection", &event)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Answers a renewal with `code`: zero issues a session with new keys, any
    /// other code rejects it. `-100` is what WeChat answered in a lab run after
    /// another desktop had taken the account over.
    struct Renewals {
        code: i32,
        calls: AtomicUsize,
    }

    impl crate::upstream::Upstream for Renewals {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn renew_session(&self, state: &AccountState, _: &str) -> Result<AccountState> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if self.code != 0 {
                return Err(wechat_protocol::ServiceRejected::new(
                    wechat_protocol::Service::AutomaticAuthentication,
                    self.code,
                )
                .into());
            }
            let mut renewed = state.clone();
            renewed.session_key.fill(100 + u8::try_from(call).unwrap());
            Ok(renewed)
        }
    }

    fn core() -> (tempfile::TempDir, Arc<Core>) {
        let (directory, core, _) = core_renewing(-100);
        (directory, core)
    }

    fn core_renewing(code: i32) -> (tempfile::TempDir, Arc<Core>, Arc<Renewals>) {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
        for account in ["one", "other"] {
            store.create_account(account).unwrap();
        }
        let upstream = Arc::new(Renewals {
            code,
            calls: AtomicUsize::new(0),
        });
        let core = Core::with_upstream(store, None, upstream.clone()).unwrap();
        for account in ["one", "other"] {
            core.save_state(account, &super::super::tests::state())
                .unwrap();
            core.store
                .put_runtime(account, "desired", b"connected")
                .unwrap();
            core.store
                .mark_validated_if_active(account, &core.ownership_generation)
                .unwrap();
        }
        (directory, core, upstream)
    }

    fn rejected(service: wechat_protocol::Service) -> anyhow::Error {
        anyhow::Error::new(wechat_protocol::ServiceRejected::new(service, -13))
            .context("request failed")
    }

    #[tokio::test]
    async fn a_lapsed_session_is_renewed_once_and_stays_signed_in() {
        let (_directory, core, upstream) = core_renewing(0);
        let before = core.session_fence("one").unwrap();
        let lapsed: Result<()> = core
            .session_request("one", "polling", |_| async {
                Err(rejected(wechat_protocol::Service::Heartbeat))
            })
            .await;
        assert!(codes::SESSION_SUPERSEDED.is(&lapsed.unwrap_err()));
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
        assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
        assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
        let renewed = core.session_fence("one").unwrap();
        assert!(renewed != before, "later requests run on the new session");
        let events = core.store.events("one", 0, 200).unwrap();
        let connection: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "account.connection")
            .map(|event| event.data.clone())
            .collect();
        assert_eq!(
            connection,
            [json!({"state":"renewed","source":"polling","serviceCode":-13})]
        );

        // A request accepted on the renewed session lets it be renewed again.
        core.session_request("one", "sync", |_| async { Ok(()) })
            .await
            .unwrap();
        let again: Result<()> = core
            .session_request("one", "sync", |_| async {
                Err(rejected(wechat_protocol::Service::Sync))
            })
            .await;
        assert!(codes::SESSION_SUPERSEDED.is(&again.unwrap_err()));
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
        assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
    }

    #[tokio::test]
    async fn a_renewed_session_that_is_never_accepted_signs_out() {
        let (_directory, core, upstream) = core_renewing(0);
        for _ in 0..2 {
            let result: Result<()> = core
                .session_request("one", "push", |_| async {
                    Err(rejected(wechat_protocol::Service::NativeEnvelope))
                })
                .await;
            assert!(result.is_err());
        }
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
        assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
        let events = core.store.events("one", 0, 200).unwrap();
        let last = events
            .iter()
            .rfind(|event| event.kind == "account.connection")
            .unwrap();
        assert_eq!(
            last.data,
            json!({"state":"auth_required","source":"push","serviceCode":-13,
                "authentication":"logged_out",
                "renewal":{"outcome":"already_renewed","serviceCode":null}})
        );
    }

    #[test]
    fn identical_resealed_state_is_preserved_but_real_changes_are_fenced() {
        let (_directory, core) = core();
        let account = "one";
        let returned = core.account_state(account).unwrap();
        let expected = core
            .store
            .runtime(account, "account-state")
            .unwrap()
            .unwrap();
        let fence = core.session_fence(account).unwrap();
        core.save_state(account, &returned).unwrap();
        let resealed = core
            .store
            .runtime(account, "account-state")
            .unwrap()
            .unwrap();
        assert_ne!(expected, resealed);
        core.save_network_state(account, &returned, &expected, &fence, Some(b"connected"))
            .unwrap();
        assert_eq!(
            core.store
                .runtime(account, "account-state")
                .unwrap()
                .unwrap(),
            resealed
        );
        core.store
            .put_runtime(account, "desired", b"disconnected")
            .unwrap();
        assert!(core
            .save_network_state(account, &returned, &expected, &fence, Some(b"connected"))
            .is_err());
        core.store
            .put_runtime(account, "desired", b"connected")
            .unwrap();
        let mut changed = returned.clone();
        changed.cookie.push(7);
        core.save_state(account, &changed).unwrap();
        assert!(core
            .save_network_state(account, &returned, &expected, &fence, Some(b"connected"))
            .is_err());
        changed.session_key.fill(8);
        core.save_state(account, &changed).unwrap();
        assert!(core
            .save_network_state(account, &changed, &expected, &fence, Some(b"connected"))
            .is_err());
    }

    #[tokio::test]
    async fn rejected_push_polling_and_sync_requests_log_out_once_without_resubmission() {
        for (source, boundary) in [
            ("push", wechat_protocol::Service::NativeEnvelope),
            ("polling", wechat_protocol::Service::Heartbeat),
            ("sync", wechat_protocol::Service::Sync),
            ("contact_sync", wechat_protocol::Service::ContactSync),
        ] {
            let (_directory, core) = core();
            let (send, _) = core
                .store
                .create_send("one", "pending", "filehelper", "hash", b"synthetic", "1")
                .unwrap();
            let calls = AtomicUsize::new(0);
            let result: Result<()> = core
                .session_request("one", source, |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(
                        anyhow::Error::new(wechat_protocol::ServiceRejected::new(boundary, -13))
                            .context("request failed"),
                    )
                })
                .await;
            assert!(result.is_err());
            let status = core.account_status("one").unwrap();
            assert_eq!(status["authenticated"], false);
            assert_eq!(status["connection"], "disconnected");
            assert_eq!(status["incomingTransport"], "disconnected");
            assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
            assert!(
                core.state_unfenced("one").is_ok(),
                "credentials remain available for an explicit login"
            );
            assert_eq!(core.account_status("other").unwrap()["authenticated"], true);
            assert_eq!(
                core.store.send("one", &send.id).unwrap().state,
                "needs_review"
            );
            assert!(core.store.queued_sends("one").unwrap().is_empty());

            let events = core.store.events("one", 0, 200).unwrap();
            let diagnostic = events
                .iter()
                .find(|event| event.kind == "account.connection")
                .unwrap();
            assert_eq!(
                diagnostic.data,
                json!({"state":"auth_required","source":source,"serviceCode":-13,
                    "authentication":"logged_out",
                    "renewal":{"outcome":"rejected","serviceCode":-100}})
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "account.updated"
                        && event.data["authentication"] == "logged_out")
                    .count(),
                1
            );
            let epoch = core.store.runtime("one", "logout-epoch").unwrap();
            let again: Result<()> = core
                .session_request("one", source, |_| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .await;
            assert!(again.is_err());
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(core.store.runtime("one", "logout-epoch").unwrap(), epoch);
        }
    }

    #[tokio::test]
    async fn local_auth_required_context_is_recognized_without_guessing_from_substrings() {
        let (_directory, core) = core();
        let failure: Result<()> = core
            .session_request("one", "push", |_| async {
                Err(anyhow::anyhow!(codes::AUTH_REQUIRED).context("request failed"))
            })
            .await;
        assert!(failure.is_err());
        assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
        let events = core.store.events("one", 0, 200).unwrap();
        let diagnostic = events
            .iter()
            .find(|event| event.kind == "account.connection")
            .unwrap();
        assert!(diagnostic.data["serviceCode"].is_null());

        for message in [
            "network timeout",
            "HTTP 503",
            // The same words without the typed rejection do not end a session.
            "Native envelope returned -13",
            "path/auth_required/cache",
            "profile -13",
        ] {
            let (_directory, active) = self::core();
            let failure: Result<()> = active
                .session_request("one", "push", |_| async {
                    Err(anyhow::anyhow!(message.to_owned()))
                })
                .await;
            assert!(failure.is_err());
            assert_eq!(
                active.account_status("one").unwrap()["authenticated"],
                true,
                "{message}"
            );
            assert!(active
                .store
                .runtime("one", "logout-epoch")
                .unwrap()
                .is_none());
        }
    }

    #[tokio::test]
    async fn late_rejection_cannot_log_out_replaced_credentials_or_a_new_login_epoch() {
        for new_login in [false, true] {
            let (_directory, core) = core();
            let (started, admitted) = tokio::sync::oneshot::channel();
            let (finish, completed) = tokio::sync::oneshot::channel();
            let worker = core.clone();
            let request = tokio::spawn(async move {
                worker
                    .session_request("one", "push", |_| async {
                        started.send(()).unwrap();
                        completed.await.unwrap();
                        Err::<(), _>(
                            wechat_protocol::ServiceRejected::new(
                                wechat_protocol::Service::NativeEnvelope,
                                -13,
                            )
                            .into(),
                        )
                    })
                    .await
            });
            admitted.await.unwrap();
            {
                let _guard = core.lock_account("one").await.unwrap();
                let mut state = super::super::tests::state();
                if new_login {
                    core.logout_local("one").unwrap();
                    let epoch = core.store.runtime("one", "logout-epoch").unwrap().unwrap();
                    core.install_login_state("one", &state, Some(&epoch))
                        .unwrap();
                } else {
                    state.request_key[0] ^= 1;
                    core.save_state("one", &state).unwrap();
                }
            }
            finish.send(()).unwrap();
            assert!(request.await.unwrap().is_err());
            assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
            assert!(!core
                .store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .any(|event| event.kind == "account.connection"
                    && event.data["state"] == "auth_required"));
        }
    }

    #[tokio::test]
    async fn a_sync_rejection_keeps_auth_required_through_its_polling_caller() {
        let (_directory, core) = core();
        let failure = core
            .session_request("one", "polling", |_| async {
                core.session_request("one", "sync", |_| async {
                    Err::<(), _>(
                        wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Sync, -13)
                            .into(),
                    )
                })
                .await
            })
            .await
            .unwrap_err();
        assert_eq!(failure.to_string(), "auth_required");
        let events = core.store.events("one", 0, 200).unwrap();
        let diagnostics: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "account.connection")
            .collect();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].data["source"], "sync");
    }

    #[tokio::test]
    async fn duplicate_failures_and_restart_keep_one_logout_fence_and_retained_data() {
        let (directory, core) = core();
        let fence = core.session_fence("one").unwrap();
        let error = anyhow::Error::new(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::Heartbeat,
            -13,
        ));
        let (one, two) = tokio::join!(
            core.logout_rejected_session("one", &fence, &error, "polling"),
            core.logout_rejected_session("one", &fence, &error, "push")
        );
        assert_eq!(usize::from(one.unwrap()) + usize::from(two.unwrap()), 1);
        let epoch = core.store.runtime("one", "logout-epoch").unwrap();
        drop(core);
        let store = Arc::new(Store::open_existing(&directory.path().join("data")).unwrap());
        let reopened = Core::new(store, None).unwrap();
        assert_eq!(
            reopened.account_status("one").unwrap()["authenticated"],
            false
        );
        assert_eq!(
            reopened.account_status("one").unwrap()["connection"],
            "disconnected"
        );
        assert_eq!(
            reopened.store.runtime("one", "logout-epoch").unwrap(),
            epoch
        );
        assert!(reopened.state_unfenced("one").is_ok());
        assert_eq!(reopened.store.accounts().unwrap().len(), 2);
    }
}
