use super::*;
use std::sync::atomic::AtomicUsize;

/// What the fake WeChat answers a renewal with.
#[derive(Clone, Copy)]
enum Reply {
    /// A session with new keys.
    NewSession,
    /// A service code. `-100` is what WeChat answered in a lab run after
    /// another desktop had taken the account over.
    Code(i32),
    /// Success, but with the keys of the rejected session.
    SameSession,
    /// The request never left.
    NotSent,
    /// The user disconnects the account while the renewal is under way.
    DisconnectedMeanwhile,
}

struct Renewals {
    reply: Reply,
    calls: AtomicUsize,
    store: Arc<Store>,
}

impl crate::upstream::Upstream for Renewals {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn heartbeat(
        &self,
        _: &mut AccountState,
        _: &[u8],
    ) -> Result<wechat_protocol::wire::Heartbeat> {
        Ok(wechat_protocol::wire::Heartbeat {
            next_interval: 30,
            selector: 0,
        })
    }
    fn renew_session(&self, state: &AccountState, _: &str) -> Result<AccountState> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        match self.reply {
            Reply::NewSession => {
                let mut renewed = state.clone();
                renewed.session_key.fill(100 + u8::try_from(call).unwrap());
                Ok(renewed)
            }
            Reply::Code(code) => Err(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::AutomaticAuthentication,
                code,
            )
            .into()),
            Reply::SameSession => Ok(state.clone()),
            Reply::NotSent => Err(anyhow::anyhow!("synthetic connect failure")
                .context(wechat_protocol::NativeRequestNotSubmitted)),
            Reply::DisconnectedMeanwhile => {
                self.store.put_runtime("one", "desired", b"disconnected")?;
                bail!("synthetic interrupted renewal")
            }
        }
    }
}

fn core() -> (tempfile::TempDir, Arc<Core>) {
    let (directory, core, _) = core_renewing(Reply::Code(-100));
    (directory, core)
}

fn core_renewing(reply: Reply) -> (tempfile::TempDir, Arc<Core>, Arc<Renewals>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    for account in ["one", "other"] {
        store.create_account(account).unwrap();
    }
    let upstream = Arc::new(Renewals {
        reply,
        calls: AtomicUsize::new(0),
        store: store.clone(),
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

async fn reject(
    core: &Arc<Core>,
    source: &str,
    service: wechat_protocol::Service,
) -> anyhow::Error {
    let result: Result<()> = core
        .session_request("one", source, |_| async { Err(rejected(service)) })
        .await;
    result.unwrap_err()
}

fn last_connection_event(core: &Core) -> serde_json::Value {
    let events = core.store.events("one", 0, 200).unwrap();
    let event = events
        .iter()
        .rfind(|event| event.kind == "account.connection")
        .unwrap();
    event.data.clone()
}

fn rejected(service: wechat_protocol::Service) -> anyhow::Error {
    anyhow::Error::new(wechat_protocol::ServiceRejected::new(service, -13))
        .context("request failed")
}

#[tokio::test]
async fn a_lapsed_session_is_renewed_once_and_stays_signed_in() {
    use wechat_protocol::Service;
    let (_directory, core, upstream) = core_renewing(Reply::NewSession);
    let before = core.session_fence("one").unwrap();
    let lapsed = reject(&core, "polling", Service::Heartbeat).await;
    assert!(codes::SESSION_SUPERSEDED.is(&lapsed));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
    assert!(
        core.session_fence("one").unwrap() != before,
        "later requests run on the new session"
    );
    assert_eq!(
        last_connection_event(&core),
        json!({"state":"renewed","source":"polling","serviceCode":-13})
    );

    // A heartbeat accepted on the renewed session shows the renewal worked,
    // so a rejection much later is renewed again.
    core.session_request("one", "polling", |_| async { Ok(()) })
        .await
        .unwrap();
    let again = reject(&core, "polling", Service::Heartbeat).await;
    assert!(codes::SESSION_SUPERSEDED.is(&again));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
}

#[tokio::test]
async fn a_renewed_session_that_is_still_rejected_signs_out() {
    use wechat_protocol::Service;
    let (_directory, core, upstream) = core_renewing(Reply::NewSession);
    reject(&core, "push", Service::NativeEnvelope).await;
    // Another kind of request working does not show that push works now.
    core.session_request("one", "contact_lookup", |_| async { Ok(()) })
        .await
        .unwrap();
    let still = reject(&core, "push", Service::NativeEnvelope).await;
    assert!(codes::AUTH_REQUIRED.is(&still));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
    assert_eq!(
        last_connection_event(&core),
        json!({"state":"auth_required","source":"push","serviceCode":-13,
            "authentication":"logged_out",
            "renewal":{"outcome":"already_renewed","serviceCode":null}})
    );
}

#[tokio::test]
async fn a_renewal_after_a_one_off_request_does_not_block_a_later_one() {
    use wechat_protocol::Service;
    let (_directory, core, upstream) = core_renewing(Reply::NewSession);
    // A Moments read is rejected and renewed; nothing reruns it.
    reject(&core, "moments", Service::NativeEnvelope).await;
    core.session_request("one", "polling", |_| async { Ok(()) })
        .await
        .unwrap();
    // The session lapses much later and the heartbeat is the first to see it.
    let lapsed = reject(&core, "polling", Service::Heartbeat).await;
    assert!(codes::SESSION_SUPERSEDED.is(&lapsed));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], true);

    // The Moments read was never repeated. It is not held against the
    // session that followed, so a Moments read that is first to see the next
    // lapse is renewed as well.
    core.session_request("one", "polling", |_| async { Ok(()) })
        .await
        .unwrap();
    let moments = reject(&core, "moments", Service::NativeEnvelope).await;
    assert!(codes::SESSION_SUPERSEDED.is(&moments));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 3);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
}

#[tokio::test]
async fn two_kinds_of_request_that_stay_rejected_do_not_renew_in_turns() {
    use wechat_protocol::Service;
    let (_directory, core, upstream) = core_renewing(Reply::NewSession);
    reject(&core, "moments", Service::NativeEnvelope).await;
    reject(&core, "favorites", Service::NativeEnvelope).await;
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    let third = reject(&core, "moments", Service::NativeEnvelope).await;
    assert!(codes::AUTH_REQUIRED.is(&third));
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
}

#[tokio::test]
async fn a_renewal_that_changes_no_key_signs_out() {
    let (_directory, core, upstream) = core_renewing(Reply::SameSession);
    reject(&core, "sync", wechat_protocol::Service::Sync).await;
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
    assert_eq!(
        last_connection_event(&core)["renewal"],
        json!({"outcome":"failed","serviceCode":null})
    );
}

#[tokio::test]
async fn a_renewal_that_was_never_sent_neither_signs_out_nor_counts() {
    let (_directory, core, upstream) = core_renewing(Reply::NotSent);
    for attempt in 1..=2 {
        let error = reject(&core, "polling", wechat_protocol::Service::Heartbeat).await;
        assert!(codes::SESSION_SUPERSEDED.is(&error));
        assert_eq!(upstream.calls.load(Ordering::SeqCst), attempt);
    }
    assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
    let events = core.store.events("one", 0, 200).unwrap();
    assert!(events
        .iter()
        .all(|event| event.kind != "account.connection"));
}

#[tokio::test]
async fn a_disconnect_during_the_renewal_is_not_turned_into_a_sign_out() {
    let (_directory, core, _) = core_renewing(Reply::DisconnectedMeanwhile);
    let epoch = core.store.runtime("one", "logout-epoch").unwrap();
    let error = reject(&core, "push", wechat_protocol::Service::NativeEnvelope).await;
    assert!(codes::SESSION_SUPERSEDED.is(&error));
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
    assert_eq!(core.store.runtime("one", "logout-epoch").unwrap(), epoch);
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
        core.recover_or_logout_rejected_session("one", &fence, &error, "polling"),
        core.recover_or_logout_rejected_session("one", &fence, &error, "push")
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

fn renewable(reply: Reply) -> (tempfile::TempDir, Arc<Core>, Arc<Renewals>) {
    let fixture = core_renewing(reply);
    let mut state = fixture.1.account_state("one").unwrap();
    state.auto_auth_key = vec![4; 16];
    fixture.1.save_state("one", &state).unwrap();
    fixture
}

#[tokio::test]
async fn proactive_renewal_starts_once_and_rechecks_the_interval_under_lock() {
    let (_directory, core, upstream) = renewable(Reply::NewSession);
    let before = core.session_fence("one").unwrap();
    assert!(!core.renew_if_due("one", 100, 60).await.unwrap());
    assert!(!core.renew_if_due("one", 159, 60).await.unwrap());
    let (a, b) = tokio::join!(
        core.renew_if_due("one", 160, 60),
        core.renew_if_due("one", 160, 60)
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
    assert!(before != core.session_fence("one").unwrap());
    assert_eq!(last_connection_event(&core)["state"], "renewed");
    assert!(!core.renew_if_due("one", 220, 0).await.unwrap());
    core.disconnect("one").unwrap();
    assert!(!core.renew_if_due("one", 220, 60).await.unwrap());
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn proactive_renewal_backs_off_without_signing_out() {
    let (_directory, core, upstream) = renewable(Reply::NotSent);
    core.record_session_renewed_at("one", 0).unwrap();
    assert!(core.renew_if_due("one", 60, 60).await.is_err());
    assert!(!core.renew_if_due("one", 659, 60).await.unwrap());
    assert!(core.renew_if_due("one", 660, 60).await.is_err());
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    assert!(core.account_state("one").is_ok());
}

#[tokio::test]
async fn proactive_rejection_keeps_the_session_and_backs_off() {
    let (_directory, core, upstream) = renewable(Reply::Code(-100));
    let before = core.session_fence("one").unwrap();
    core.record_session_renewed_at("one", 0).unwrap();
    let error = core.renew_if_due("one", 60, 60).await.unwrap_err();
    assert!(!authentication_required(&error));
    assert!(!core.renew_if_due("one", 659, 60).await.unwrap());
    assert!(core.renew_if_due("one", 660, 60).await.is_err());
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 2);
    assert!(before == core.session_fence("one").unwrap());
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
    let error = reject(&core, "polling", wechat_protocol::Service::Heartbeat).await;
    assert!(authentication_required(&error));
    assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
}

#[tokio::test]
async fn proactive_failure_preserves_disconnect() {
    let (_directory, core, _) = renewable(Reply::DisconnectedMeanwhile);
    core.record_session_renewed_at("one", 0).unwrap();
    assert!(!core.renew_if_due("one", 60, 60).await.unwrap());
    assert!(core.store.runtime("one", "logged-out").unwrap().is_none());
}

#[tokio::test]
async fn proactive_failure_still_polls_without_reporting_a_connection_failure() {
    let (_directory, core, upstream) = renewable(Reply::Code(-100));
    let state = core.account_state("one").unwrap();
    core.test_managed_profile("one", &state).unwrap();
    core.store
        .put_runtime("one", "history-caught-up", b"1")
        .unwrap();
    core.record_session_renewed_at("one", 0).unwrap();
    let mut schedule = super::super::worker_loop::WorkerSchedule::new(&core, "one").unwrap();
    schedule.renewal_interval = 60;
    assert!(core.worker_pass("one", &mut schedule, &Instant::now).await);
    assert_eq!(schedule.delay, 30);
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
    assert!(!core
        .store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|event| event.kind == "account.connection"
            && event.data["state"] == "connection_unavailable"));
}

#[tokio::test]
async fn malformed_renewal_time_restarts_the_interval() {
    let (_directory, core, upstream) = renewable(Reply::NewSession);
    for value in [b"invalid".as_slice(), &[0xff]] {
        core.store
            .put_runtime("one", "last-session-renew-at", value)
            .unwrap();
        super::super::worker_loop::WorkerSchedule::new(&core, "one").unwrap();
        assert!(!core.renew_if_due("one", 100, 60).await.unwrap());
        assert_eq!(core.last_session_renew_at("one").unwrap(), Some(100));
    }
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);
}
