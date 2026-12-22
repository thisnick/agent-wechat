use super::*;
use std::sync::atomic::{AtomicI64, AtomicUsize};
use std::sync::{Mutex as StdMutex, OnceLock, Weak};

/// When the synthetic account signs in (Unix seconds).
const LOGIN: i64 = 1_800_000_000;
const MINUTE: i64 = 60;
const DAY: i64 = 24 * 60 * MINUTE;

/// What the fake WeChat answers a renewal with.
#[derive(Clone, Copy)]
enum Reply {
    /// A session with new keys.
    NewSession,
    /// A service code.
    Code(i32),
    /// The request never left.
    NotSent,
    /// The user disconnects the account while the renewal is under way.
    DisconnectedMeanwhile,
}

struct Fake {
    reply: StdMutex<Reply>,
    calls: AtomicUsize,
    names: StdMutex<Vec<String>>,
    core: OnceLock<Weak<Core>>,
    /// For each renewal, whether every send, media and operation gate of the
    /// account was held while it ran.
    gates_held: StdMutex<Vec<bool>>,
}

impl crate::upstream::Upstream for Fake {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn renew_session(&self, state: &AccountState, computer_name: &str) -> Result<AccountState> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        self.names.lock().unwrap().push(computer_name.to_owned());
        let core = self.core.get().and_then(Weak::upgrade).unwrap();
        let operations_held = core
            .operation_gates
            .lock()
            .unwrap()
            .iter()
            .filter(|((owner, _), _)| owner == "one")
            .all(|(_, gate)| gate.try_lock().is_err());
        let held = core.text_send_gate("one")?.try_lock().is_err()
            && core.media_gate("one")?.try_lock().is_err()
            && operations_held;
        self.gates_held.lock().unwrap().push(held);
        match *self.reply.lock().unwrap() {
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
            Reply::NotSent => Err(anyhow::anyhow!("synthetic connect failure")
                .context(wechat_protocol::NativeRequestNotSubmitted)),
            Reply::DisconnectedMeanwhile => {
                core.store.put_runtime("one", "desired", b"disconnected")?;
                bail!("synthetic interrupted renewal")
            }
        }
    }
}

/// A signed-in account "one" on a core whose clock the test sets.
struct Lab {
    _directory: tempfile::TempDir,
    core: Arc<Core>,
    fake: Arc<Fake>,
    clock: Arc<AtomicI64>,
}

fn lab(reply: Reply) -> Lab {
    lab_with_key(reply, vec![4; 16])
}

fn lab_with_key(reply: Reply, auto_auth_key: Vec<u8>) -> Lab {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let fake = Arc::new(Fake {
        reply: StdMutex::new(reply),
        calls: AtomicUsize::new(0),
        names: StdMutex::new(Vec::new()),
        core: OnceLock::new(),
        gates_held: StdMutex::new(Vec::new()),
    });
    let clock = Arc::new(AtomicI64::new(LOGIN));
    let time = clock.clone();
    let core = Core::with_upstream_and_clock(
        store,
        None,
        fake.clone(),
        Arc::new(move || time.load(Ordering::SeqCst)),
    )
    .unwrap();
    fake.core.set(Arc::downgrade(&core)).unwrap();
    let mut state = super::super::super::tests::state();
    state.auto_auth_key = auto_auth_key;
    core.install_login_state("one", &state, None).unwrap();
    Lab {
        _directory: directory,
        core,
        fake,
        clock,
    }
}

impl Lab {
    fn at(&self, time: i64) {
        self.clock.store(time, Ordering::SeqCst);
    }
    fn now(&self) -> i64 {
        self.clock.load(Ordering::SeqCst)
    }
    fn reply(&self, reply: Reply) {
        *self.fake.reply.lock().unwrap() = reply;
    }
    fn calls(&self) -> usize {
        self.fake.calls.load(Ordering::SeqCst)
    }
    async fn check(&self) -> ScheduleCheck {
        self.core.renew_session_if_due("one").await.unwrap()
    }
    fn schedule(&self) -> Schedule {
        self.core.renewal_schedule("one").unwrap().unwrap()
    }
    fn signed_in(&self) -> bool {
        self.core.account_status("one").unwrap()["authenticated"] == true
            && self
                .core
                .store
                .runtime("one", "logged-out")
                .unwrap()
                .is_none()
    }
    fn last_connection_event(&self) -> serde_json::Value {
        let events = self.core.store.events("one", 0, 200).unwrap();
        let event = events
            .iter()
            .rfind(|event| event.kind == "account.connection")
            .unwrap();
        event.data.clone()
    }
}

#[tokio::test]
async fn a_login_starts_the_schedule_and_a_due_renewal_runs_once() {
    let lab = lab(Reply::NewSession);
    assert_eq!(lab.schedule(), Schedule::issued(LOGIN));
    lab.at(LOGIN + DAY - 1);
    assert_eq!(lab.check().await, ScheduleCheck::Wait { at: LOGIN + DAY });
    assert_eq!(lab.calls(), 0);

    let before = lab.core.session_fence("one").unwrap();
    lab.at(LOGIN + DAY);
    let renewed = lab.check().await;
    assert_eq!(
        renewed,
        ScheduleCheck::Renewed {
            at: LOGIN + 2 * DAY
        }
    );
    assert_eq!(lab.calls(), 1);
    assert!(lab.signed_in());
    assert!(lab.core.session_fence("one").unwrap() != before);
    // Nothing rejected the session, so the event names no request.
    assert_eq!(lab.last_connection_event(), json!({"state":"renewed"}));
    assert_eq!(lab.schedule(), Schedule::issued(LOGIN + DAY));

    // The next one counts from the new session.
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Wait {
            at: LOGIN + 2 * DAY
        }
    );
    assert_eq!(lab.calls(), 1);
}

#[tokio::test]
async fn checks_at_the_same_time_renew_once() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    let (first, second) = tokio::join!(lab.check(), lab.check());
    assert_eq!(lab.calls(), 1);
    let renewed = ScheduleCheck::Renewed {
        at: LOGIN + 2 * DAY,
    };
    let waiting = ScheduleCheck::Wait {
        at: LOGIN + 2 * DAY,
    };
    assert!(
        [(renewed, waiting), (waiting, renewed)].contains(&(first, second)),
        "{first:?} {second:?}"
    );
}

#[tokio::test]
async fn a_renewal_that_does_not_go_through_backs_off_and_stays_signed_in() {
    let lab = lab(Reply::Code(-100));
    lab.at(LOGIN + DAY);
    let mut waits = Vec::new();
    for _ in 0..8 {
        let now = lab.now();
        let check = lab.check().await;
        let ScheduleCheck::Failed {
            at,
            outcome,
            service_code,
        } = check
        else {
            panic!("{check:?}");
        };
        assert_eq!(
            (outcome, service_code),
            (RenewalOutcome::Rejected, Some(-100))
        );
        waits.push((at - now) / MINUTE);
        // A restarted worker keeps the wait.
        assert_eq!(WorkerRenewal::new(&lab.core, "one").next_check, at);
        lab.at(at - 1);
        assert_eq!(lab.check().await, ScheduleCheck::Wait { at });
        lab.at(at);
    }
    assert_eq!(waits, [10, 20, 40, 80, 160, 320, 360, 360]);
    assert_eq!(lab.calls(), 8);
    assert!(lab.signed_in());

    // A renewal that goes through starts the schedule over.
    lab.reply(Reply::NewSession);
    let now = lab.now();
    assert_eq!(lab.check().await, ScheduleCheck::Renewed { at: now + DAY });
    assert_eq!(lab.schedule(), Schedule::issued(now));
}

#[tokio::test]
async fn a_renewal_that_never_left_does_not_lengthen_the_wait() {
    let lab = lab(Reply::Code(-100));
    lab.at(LOGIN + DAY);
    let wait = |check: ScheduleCheck, now: i64| match check {
        ScheduleCheck::Failed { at, .. } => (at - now) / MINUTE,
        other => panic!("{other:?}"),
    };
    let mut waits = Vec::new();
    for reply in [
        Reply::Code(-100),
        Reply::NotSent,
        Reply::NotSent,
        Reply::Code(-100),
    ] {
        lab.reply(reply);
        let now = lab.now();
        let check = lab.check().await;
        waits.push(wait(check, now));
        lab.at(lab.schedule().retry_at.unwrap());
    }
    assert_eq!(waits, [10, 10, 10, 20]);
    assert!(lab.signed_in());
}

#[tokio::test]
async fn a_send_a_media_job_or_another_change_under_way_puts_the_renewal_off() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    let busy = ScheduleCheck::Busy {
        at: LOGIN + DAY + MINUTE,
    };
    let send = lab
        .core
        .text_send_gate("one")
        .unwrap()
        .try_lock_owned()
        .unwrap();
    assert_eq!(lab.check().await, busy);
    drop(send);
    let media = lab.core.lock_media_job("one").await.unwrap();
    assert_eq!(lab.check().await, busy);
    drop(media);
    let forward = lab
        .core
        .lock_operation("one", "message_forward")
        .await
        .unwrap();
    assert_eq!(lab.check().await, busy);
    assert_eq!(lab.calls(), 0);
    assert_eq!(
        lab.schedule(),
        Schedule::issued(LOGIN),
        "a wait is no failure"
    );
    drop(forward);

    // Free again: the renewal runs, holding every gate so that nothing starts
    // on the old keys meanwhile.
    assert!(matches!(lab.check().await, ScheduleCheck::Renewed { .. }));
    assert_eq!(*lab.fake.gates_held.lock().unwrap(), [true]);
}

#[tokio::test]
async fn a_request_to_wechat_under_way_puts_the_renewal_off_but_push_does_not() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    let (started, running) = tokio::sync::oneshot::channel();
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let core = lab.core.clone();
    let comment = tokio::spawn(async move {
        core.session_request("one", "moments", |_| async move {
            started.send(()).unwrap();
            finished.await.unwrap();
            Ok(())
        })
        .await
    });
    running.await.unwrap();
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Busy {
            at: LOGIN + DAY + MINUTE
        }
    );
    finish.send(()).unwrap();
    comment.await.unwrap().unwrap();
    assert_eq!(lab.calls(), 0);

    // The push session lasts as long as its connection; new keys only make
    // it reconnect.
    let (started, running) = tokio::sync::oneshot::channel();
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let core = lab.core.clone();
    let push = tokio::spawn(async move {
        core.push_session_request("one", |_| async move {
            started.send(()).unwrap();
            finished.await.unwrap();
            Ok(())
        })
        .await
    });
    running.await.unwrap();
    assert!(matches!(lab.check().await, ScheduleCheck::Renewed { .. }));
    finish.send(()).unwrap();
    push.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_check_that_fails_backs_off() {
    let lab = lab(Reply::NewSession);
    let mut worker = WorkerRenewal::new(&lab.core, "one");
    lab.core
        .store
        .put_runtime("one", "account-state", b"unreadable")
        .unwrap();
    let mut waits = Vec::new();
    lab.at(LOGIN + DAY);
    for _ in 0..3 {
        lab.core.run_session_renewal("one", &mut worker).await;
        waits.push((worker.next_check - lab.now()) / MINUTE);
        lab.at(worker.next_check);
    }
    assert_eq!(waits, [10, 20, 40]);
    assert_eq!(lab.calls(), 0);
}

#[tokio::test]
async fn a_call_puts_the_renewal_off() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    lab.core
        .call_service("one")
        .unwrap()
        .recover_unknown("one", "synthetic-call")
        .unwrap();
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Busy {
            at: LOGIN + DAY + MINUTE
        }
    );
    assert_eq!(lab.calls(), 0);
}

#[tokio::test]
async fn a_ringing_call_puts_the_renewal_off() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    let authority = lab.core.cached_call_authority("one").unwrap();
    lab.core
        .call_service("one")
        .unwrap()
        .offer(
            authority.authority().clone(),
            "synthetic-call".into(),
            "synthetic_peer".into(),
            Duration::from_secs(60),
        )
        .await
        .unwrap();
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Busy {
            at: LOGIN + DAY + MINUTE
        }
    );
    assert_eq!(lab.calls(), 0);
}

#[tokio::test]
async fn a_download_under_way_puts_the_renewal_off() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY);
    let download = lab.core.download_permit("one").await.unwrap();
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Busy {
            at: LOGIN + DAY + MINUTE
        }
    );
    drop(download);
    assert!(matches!(lab.check().await, ScheduleCheck::Renewed { .. }));
}

#[tokio::test]
async fn a_disconnect_during_the_renewal_is_no_failure() {
    let lab = lab(Reply::DisconnectedMeanwhile);
    lab.at(LOGIN + DAY);
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Wait {
            at: LOGIN + DAY + MINUTE
        }
    );
    assert_eq!(lab.calls(), 1);
    assert_eq!(lab.schedule(), Schedule::issued(LOGIN));
    assert!(lab
        .core
        .store
        .runtime("one", "logged-out")
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn an_account_without_a_saved_login_or_its_key_is_left_alone() {
    let keyless = lab_with_key(Reply::NewSession, Vec::new());
    keyless.at(LOGIN + DAY);
    assert_eq!(
        keyless.check().await,
        ScheduleCheck::Wait {
            at: LOGIN + 2 * DAY
        }
    );
    assert_eq!(keyless.calls(), 0);

    let signed_out = lab(Reply::NewSession);
    signed_out.core.logout_local("one").unwrap();
    signed_out
        .core
        .store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    signed_out.at(LOGIN + DAY);
    assert_eq!(
        signed_out.check().await,
        ScheduleCheck::Wait {
            at: LOGIN + 2 * DAY
        }
    );
    assert_eq!(signed_out.calls(), 0);
}

#[tokio::test]
async fn a_missing_or_unreadable_schedule_counts_from_the_first_look() {
    let lab = lab(Reply::NewSession);
    for record in [None, Some(b"{".as_slice())] {
        match record {
            None => lab.core.store.clear_runtime("one", SCHEDULE_KEY).unwrap(),
            Some(bytes) => lab
                .core
                .store
                .put_runtime("one", SCHEDULE_KEY, bytes)
                .unwrap(),
        }
        assert_eq!(WorkerRenewal::new(&lab.core, "one").next_check, 0);
        let now = lab.now() + 3 * DAY;
        lab.at(now);
        assert_eq!(lab.check().await, ScheduleCheck::Wait { at: now + DAY });
        assert_eq!(lab.schedule(), Schedule::issued(now));
    }
    assert_eq!(lab.calls(), 0);
}

#[tokio::test]
async fn a_renewal_after_a_rejected_request_starts_the_schedule_over() {
    let lab = lab(Reply::NewSession);
    lab.at(LOGIN + DAY / 2);
    let rejected: Result<()> = lab
        .core
        .session_request("one", "polling", |_| async {
            Err(anyhow::Error::new(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::Heartbeat,
                -13,
            )))
        })
        .await;
    assert!(codes::SESSION_SUPERSEDED.is(&rejected.unwrap_err()));
    assert_eq!(lab.schedule(), Schedule::issued(LOGIN + DAY / 2));
    lab.at(LOGIN + DAY);
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Wait {
            at: LOGIN + DAY + DAY / 2
        }
    );
    assert_eq!(lab.calls(), 1);
}

#[tokio::test]
async fn the_interval_can_be_changed_or_turned_off() {
    let lab = lab(Reply::NewSession);
    let short = Duration::from_secs(5 * 60);
    assert!(lab
        .core
        .configure_session_renewal(Some(short - Duration::from_secs(1)))
        .is_err());
    lab.core.configure_session_renewal(Some(short)).unwrap();
    assert_eq!(WorkerRenewal::new(&lab.core, "one").next_check, LOGIN + 300);
    lab.at(LOGIN + 300);
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Renewed { at: LOGIN + 600 }
    );

    lab.core.configure_session_renewal(None).unwrap();
    assert_eq!(WorkerRenewal::new(&lab.core, "one").next_check, i64::MAX);
    lab.at(LOGIN + 2 * DAY);
    assert_eq!(lab.check().await, ScheduleCheck::Off);
    assert_eq!(lab.calls(), 1);
}

#[tokio::test]
async fn the_worker_reads_nothing_until_a_renewal_could_be_due() {
    let lab = lab(Reply::Code(-100));
    let mut worker = WorkerRenewal::new(&lab.core, "one");
    assert_eq!(worker.next_check, LOGIN + DAY);
    lab.at(LOGIN + DAY - 1);
    let before = lab.core.store.counts();
    lab.core.run_session_renewal("one", &mut worker).await;
    let work = lab.core.store.counts().since(&before);
    assert_eq!(work.statement_count(), 0, "{}", work.describe());

    lab.at(LOGIN + DAY);
    lab.core.run_session_renewal("one", &mut worker).await;
    assert_eq!(worker.next_check, LOGIN + DAY + 10 * MINUTE);
    lab.reply(Reply::NewSession);
    lab.at(worker.next_check);
    lab.core.run_session_renewal("one", &mut worker).await;
    assert_eq!(worker.next_check, LOGIN + DAY + 10 * MINUTE + DAY);
    assert_eq!(lab.calls(), 2);
    assert!(lab.signed_in());
}

#[test]
fn retries_double_from_ten_minutes_to_at_most_six_hours() {
    let waits: Vec<i64> = (1..=10)
        .map(|failures| retry_delay(failures) / MINUTE)
        .collect();
    assert_eq!(waits, [10, 20, 40, 80, 160, 320, 360, 360, 360, 360]);
    assert_eq!(retry_delay(u32::MAX), 6 * 60 * MINUTE);
}

#[tokio::test]
async fn scheduled_renewal_sends_configured_computer_name() {
    let lab = lab(Reply::NewSession);
    lab.core.configure_computer_name("Scheduled Box").unwrap();
    lab.at(LOGIN + DAY);
    assert_eq!(
        lab.check().await,
        ScheduleCheck::Renewed {
            at: LOGIN + 2 * DAY
        }
    );
    assert_eq!(lab.fake.names.lock().unwrap().as_slice(), ["Scheduled Box"]);
}
