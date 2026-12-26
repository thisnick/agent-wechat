use super::*;
use crate::{
    unsafe_rpc_types::{
        UnsafeRpcAlreadySubmitted, UnsafeRpcBaseRequestMode, UnsafeRpcEnvelopeRejected,
        UnsafeRpcPriorState, UnsafeRpcRequest, UnsafeRpcTransport,
    },
    upstream::{TextSendGuard, Upstream, UpstreamKind},
};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
    Mutex,
};
use wechat_protocol::{
    raw_rpc::{RawRpcReply, RawRpcReplyTooLarge, RawRpcRequest},
    AccountState, Service, ServiceRejected,
};

enum StubBehavior {
    Reply {
        bytes: Vec<u8>,
        cookie: Vec<u8>,
    },
    DropAfterSubmit,
    EnvelopeError(i32),
    ReplyTooLarge,
    SignOutSession,
    BlockUntilSignaled {
        entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        cookie: Vec<u8>,
        bytes: Vec<u8>,
    },
}

struct StubUpstream {
    calls: AtomicUsize,
    renew_calls: AtomicUsize,
    session_dead: AtomicBool,
    reject_renewal: AtomicBool,
    next: Mutex<std::collections::VecDeque<StubBehavior>>,
}

impl StubUpstream {
    fn new(behaviors: Vec<StubBehavior>) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            renew_calls: AtomicUsize::new(0),
            session_dead: AtomicBool::new(false),
            reject_renewal: AtomicBool::new(false),
            next: Mutex::new(behaviors.into()),
        })
    }
}

impl Upstream for StubUpstream {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn renew_session(&self, state: &AccountState, _computer_name: &str) -> Result<AccountState> {
        self.renew_calls.fetch_add(1, AtomicOrdering::SeqCst);
        if self.reject_renewal.load(AtomicOrdering::SeqCst) {
            return Err(anyhow::Error::new(ServiceRejected::new(
                Service::NativeEnvelope,
                ServiceRejected::SESSION_REJECTED,
            )));
        }
        let mut next = state.clone();
        next.session_key = vec![7; 16];
        Ok(next)
    }

    fn raw_authenticated_rpc_guarded(
        &self,
        state: &mut AccountState,
        request: RawRpcRequest,
        before_submit: TextSendGuard,
    ) -> Result<RawRpcReply> {
        let behavior = self
            .next
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(StubBehavior::Reply {
                bytes: vec![8, 0],
                cookie: Vec::new(),
            });
        before_submit()?;
        self.calls.fetch_add(1, AtomicOrdering::SeqCst);
        if self.session_dead.load(AtomicOrdering::SeqCst) {
            return Err(anyhow::Error::new(ServiceRejected::new(
                Service::NativeEnvelope,
                ServiceRejected::SESSION_REJECTED,
            )));
        }
        match behavior {
            StubBehavior::Reply { bytes, cookie } => {
                let updated = !cookie.is_empty();
                if updated {
                    state.cookie = cookie;
                }
                Ok(RawRpcReply::new(bytes, updated))
            }
            StubBehavior::DropAfterSubmit => {
                // Intentionally embed request bytes in the raw transport error to prove
                // `handle_unsafe_rpc_failure` strips it and never leaks it to callers.
                let leaked = String::from_utf8_lossy(request.body()).into_owned();
                anyhow::bail!("transport dropped while sending {leaked}")
            }
            StubBehavior::EnvelopeError(code) => Err(anyhow::Error::new(ServiceRejected::new(
                Service::NativeEnvelope,
                code,
            ))),
            StubBehavior::ReplyTooLarge => Err(anyhow::Error::new(RawRpcReplyTooLarge)),
            StubBehavior::SignOutSession => {
                self.session_dead.store(true, AtomicOrdering::SeqCst);
                self.reject_renewal.store(true, AtomicOrdering::SeqCst);
                Ok(RawRpcReply::new(vec![10, 2, 8, 0], false))
            }
            StubBehavior::BlockUntilSignaled {
                entered,
                release,
                cookie,
                bytes,
            } => {
                if let Some(tx) = entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let rx = release.lock().unwrap().take().unwrap();
                let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
                let updated = !cookie.is_empty();
                if updated {
                    state.cookie = cookie;
                }
                Ok(RawRpcReply::new(bytes, updated))
            }
        }
    }
}

fn setup_account(dir: &std::path::Path, upstream: Arc<dyn Upstream>) -> Arc<Core> {
    let store = Arc::new(Store::open(&dir.join("data")).unwrap());
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    core.configure_allow_unsafe_protocol(true);
    if store.account("one").is_err() {
        core.create_account("one").unwrap();
        let state = crate::runtime::tests::state();
        core.save_state("one", &state).unwrap();
    }
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    core
}

fn sample_request(body: &[u8]) -> UnsafeRpcRequest {
    UnsafeRpcRequest {
        transport: UnsafeRpcTransport::Short,
        cgi: 222,
        path: "/cgi-bin/micromsg-bin/sendappmsg".into(),
        body_base64: base64::engine::general_purpose::STANDARD.encode(body),
        base_request: UnsafeRpcBaseRequestMode::Caller,
        base_request_scene: None,
        timeout_seconds: Some(10),
    }
}

fn dir_contains_bytes(root: &std::path::Path, needle: &[u8]) -> bool {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                stack.push(entry_path);
            } else if let Ok(bytes) = std::fs::read(&entry_path) {
                if bytes.windows(needle.len()).any(|w| w == needle) {
                    return true;
                }
            }
        }
    }
    false
}

#[tokio::test]
async fn unsafe_rpc_disabled_by_default_and_validates_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = StubUpstream::new(vec![]);
    let core = setup_account(dir.path(), upstream.clone());
    core.configure_allow_unsafe_protocol(false);

    let err = core
        .execute_unsafe_rpc("one", "key-disabled", &sample_request(b"hi"))
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_PROTOCOL_DISABLED.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 0);

    core.configure_allow_unsafe_protocol(true);
    let mut long_req = sample_request(b"hi");
    long_req.transport = UnsafeRpcTransport::Long;
    let err = core
        .execute_unsafe_rpc("one", "key-long", &long_req)
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_TRANSPORT.is(&err));

    let mut bad_path = sample_request(b"hi");
    bad_path.path = "/cgi-bin/../escape".into();
    let err = core
        .execute_unsafe_rpc("one", "key-path", &bad_path)
        .await
        .unwrap_err();
    assert!(codes::INVALID_RAW_RPC_REQUEST.is(&err));

    let mut bad_b64 = sample_request(b"");
    bad_b64.body_base64 = "!!!not-base64!!!".into();
    let err = core
        .execute_unsafe_rpc("one", "key-b64", &bad_b64)
        .await
        .unwrap_err();
    assert!(codes::INVALID_RAW_RPC_BODY.is(&err));
    assert!(!format!("{err:#}").contains("not-base64"));

    // PrependField1 rejects payloads that already contain protobuf field 1.
    let field1 =
        wechat_protocol::protobuf::message(&[wechat_protocol::protobuf::uint(1, 5)]).unwrap();
    let mut dup_field1 = sample_request(&field1);
    dup_field1.base_request = UnsafeRpcBaseRequestMode::PrependField1;
    let err = core
        .execute_unsafe_rpc("one", "key-field1", &dup_field1)
        .await
        .unwrap_err();
    assert!(codes::INVALID_RAW_RPC_BODY.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 0);
}

#[tokio::test]
async fn request_and_reply_markers_never_appear_in_debug_errors_or_sidecar_files() {
    let dir = tempfile::tempdir().unwrap();
    let req_marker = b"UNSAFE_REQ_MARKER_7731_DO_NOT_LEAK";
    let reply_marker = b"UNSAFE_REPLY_MARKER_8842_DO_NOT_LEAK";
    let upstream = StubUpstream::new(vec![
        StubBehavior::Reply {
            bytes: reply_marker.to_vec(),
            cookie: vec![1, 2, 3, 4],
        },
        StubBehavior::DropAfterSubmit,
    ]);
    let core = setup_account(dir.path(), upstream);

    let req = sample_request(req_marker);
    assert!(!format!("{req:?}").contains("UNSAFE_REQ_MARKER_7731"));

    let resp = core
        .execute_unsafe_rpc("one", "key-marker-ok", &req)
        .await
        .unwrap();
    assert!(resp.cookie_updated);
    assert_eq!(resp.reply_bytes, reply_marker.len());
    assert!(!format!("{resp:?}").contains("UNSAFE_REPLY_MARKER_8842"));

    let err = core
        .execute_unsafe_rpc("one", "key-marker-drop", &req)
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_RPC_UNCERTAIN.is(&err));
    assert!(!format!("{err:#}").contains("UNSAFE_REQ_MARKER_7731"));
    assert!(!format!("{err:?}").contains("UNSAFE_REQ_MARKER_7731"));

    // Neither raw marker nor its base64 encoding may exist anywhere in the data dir.
    let req_b64 = base64::engine::general_purpose::STANDARD.encode(req_marker);
    let reply_b64 = base64::engine::general_purpose::STANDARD.encode(reply_marker);
    assert!(!dir_contains_bytes(dir.path(), req_marker));
    assert!(!dir_contains_bytes(dir.path(), reply_marker));
    assert!(!dir_contains_bytes(dir.path(), req_b64.as_bytes()));
    assert!(!dir_contains_bytes(dir.path(), reply_b64.as_bytes()));

    let events = core.store.events("one", 0, 100).unwrap();
    for event in events {
        let raw = serde_json::to_string(&event.data).unwrap();
        assert!(!raw.contains("UNSAFE_REQ_MARKER_7731"));
        assert!(!raw.contains("UNSAFE_REPLY_MARKER_8842"));
    }
}

#[tokio::test]
async fn lost_reply_is_uncertain_never_retried_and_idempotency_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let req = sample_request(b"payload-once");
    let other_req = sample_request(b"payload-different");

    {
        let upstream = StubUpstream::new(vec![
            StubBehavior::Reply {
                bytes: vec![1, 2, 3],
                cookie: vec![4, 5, 6, 7],
            },
            StubBehavior::DropAfterSubmit,
        ]);
        let core = setup_account(dir.path(), upstream.clone());

        let resp = core.execute_unsafe_rpc("one", "k-ok", &req).await.unwrap();
        assert_eq!(resp.reply_bytes, 3);
        assert!(resp.cookie_updated);
        assert_eq!(core.account_state("one").unwrap().cookie, vec![4, 5, 6, 7]);
        assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);

        // Repeat with same key & same request -> refused without re-firing.
        let repeat = core
            .execute_unsafe_rpc("one", "k-ok", &req)
            .await
            .unwrap_err();
        assert_eq!(
            UnsafeRpcAlreadySubmitted::find(&repeat).map(|e| e.prior_state()),
            Some(UnsafeRpcPriorState::Completed)
        );
        assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);

        // Repeat with same key & different payload -> idempotency_conflict.
        let conflict = core
            .execute_unsafe_rpc("one", "k-ok", &other_req)
            .await
            .unwrap_err();
        assert!(codes::IDEMPOTENCY_CONFLICT.is(&conflict));
        assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);

        // Lost reply -> uncertain, never retried.
        let dropped = core
            .execute_unsafe_rpc("one", "k-drop", &req)
            .await
            .unwrap_err();
        assert!(codes::UNSAFE_RPC_UNCERTAIN.is(&dropped));
        assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);

        let repeat_uncertain = core
            .execute_unsafe_rpc("one", "k-drop", &req)
            .await
            .unwrap_err();
        assert_eq!(
            UnsafeRpcAlreadySubmitted::find(&repeat_uncertain).map(|e| e.prior_state()),
            Some(UnsafeRpcPriorState::Uncertain)
        );
        assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);
    }

    // Reopen Store + Core (simulated daemon restart) and re-verify both keys.
    let upstream_after = StubUpstream::new(vec![]);
    let restarted = setup_account(dir.path(), upstream_after.clone());

    let after_ok = restarted
        .execute_unsafe_rpc("one", "k-ok", &req)
        .await
        .unwrap_err();
    assert_eq!(
        UnsafeRpcAlreadySubmitted::find(&after_ok).map(|e| e.prior_state()),
        Some(UnsafeRpcPriorState::Completed)
    );
    let after_drop = restarted
        .execute_unsafe_rpc("one", "k-drop", &req)
        .await
        .unwrap_err();
    assert_eq!(
        UnsafeRpcAlreadySubmitted::find(&after_drop).map(|e| e.prior_state()),
        Some(UnsafeRpcPriorState::Uncertain)
    );
    assert_eq!(upstream_after.calls.load(AtomicOrdering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logout_during_request_blocks_stale_cookie_write_and_pre_submit_aborts() {
    let dir = tempfile::tempdir().unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let upstream = StubUpstream::new(vec![StubBehavior::BlockUntilSignaled {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(Some(release_rx)),
        cookie: vec![9, 9, 9, 9],
        bytes: vec![4, 5, 6],
    }]);
    let core = setup_account(dir.path(), upstream.clone());

    let core_task = core.clone();
    let handle = tokio::spawn(async move {
        core_task
            .execute_unsafe_rpc("one", "k-midflight", &sample_request(b"midflight"))
            .await
    });

    // Wait until the request has released the account lock and entered transport.
    tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
        .await
        .unwrap()
        .unwrap();
    // Log out locally while the raw RPC is in flight.
    core.logout_local("one").unwrap();
    release_tx.send(()).unwrap();

    let resp = handle.await.unwrap().unwrap();
    assert!(!resp.cookie_updated);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
    // Stale cookie from the pre-logout session was NOT written back over logout.
    assert!(core.account_state("one").is_err());

    // Subsequent call on the logged-out account is rejected before transport.
    let err = core
        .execute_unsafe_rpc("one", "k-after-logout", &sample_request(b"after"))
        .await
        .unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);
}

#[tokio::test]
async fn caller_sign_out_request_breaks_session_and_daemon_reports_signed_out_without_looping() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = StubUpstream::new(vec![StubBehavior::SignOutSession]);
    let core = setup_account(dir.path(), upstream.clone());

    // 1. Caller sends their own sign-out request; WeChat accepts and kills the session.
    let logout_req = UnsafeRpcRequest {
        transport: UnsafeRpcTransport::Short,
        cgi: 282,
        path: "/cgi-bin/micromsg-bin/logout".into(),
        body_base64: base64::engine::general_purpose::STANDARD.encode(b""),
        base_request: UnsafeRpcBaseRequestMode::Caller,
        base_request_scene: None,
        timeout_seconds: Some(10),
    };
    let ok = core
        .execute_unsafe_rpc("one", "k-signout", &logout_req)
        .await
        .unwrap();
    assert_eq!(ok.cgi, 282);
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);

    // 2. Next request receives -13; daemon attempts renewal once, renewal fails,
    //    daemon signs the account out locally and emits `auth_required`.
    let err = core
        .execute_unsafe_rpc("one", "k-next", &sample_request(b"after-signout"))
        .await
        .unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);
    assert_eq!(upstream.renew_calls.load(AtomicOrdering::SeqCst), 1);
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);

    let events = core.store.events("one", 0, 50).unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "account.connection"
            && event.data["state"] == "auth_required"
            && event.data["authentication"] == "logged_out"
            && event.data["serviceCode"] == -13
    }));

    // 3. Repeated calls immediately report `auth_required` without any further
    //    network or renewal attempts (no retry/renewal loop).
    for i in 0..3 {
        let again = core
            .execute_unsafe_rpc("one", &format!("k-loop-{i}"), &sample_request(b"again"))
            .await
            .unwrap_err();
        assert!(codes::AUTH_REQUIRED.is(&again));
    }
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);
    assert_eq!(upstream.renew_calls.load(AtomicOrdering::SeqCst), 1);
}

#[tokio::test]
async fn non_session_envelope_rejection_and_reply_too_large_are_classified() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = StubUpstream::new(vec![
        StubBehavior::EnvelopeError(-301),
        StubBehavior::ReplyTooLarge,
    ]);
    let core = setup_account(dir.path(), upstream.clone());

    let err = core
        .execute_unsafe_rpc("one", "k-env", &sample_request(b"a"))
        .await
        .unwrap_err();
    assert_eq!(
        UnsafeRpcEnvelopeRejected::find(&err).map(|e| e.service_code()),
        Some(-301)
    );

    let err = core
        .execute_unsafe_rpc("one", "k-big", &sample_request(b"b"))
        .await
        .unwrap_err();
    assert!(codes::UNSAFE_RPC_REPLY_TOO_LARGE.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);
}

#[tokio::test]
async fn outer_session_rejection_clears_receipt_so_retry_after_renewal_succeeds_once() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = StubUpstream::new(vec![
        StubBehavior::EnvelopeError(ServiceRejected::SESSION_REJECTED),
        StubBehavior::Reply {
            bytes: vec![0x08, 0x2a],
            cookie: vec![1, 2, 3],
        },
    ]);
    let core = setup_account(dir.path(), upstream.clone());
    let req = sample_request(b"renew-retry-body");

    // 1. Outer -13 triggers renewal once and returns retryable session_superseded.
    let err = core
        .execute_unsafe_rpc("one", "k-renew", &req)
        .await
        .unwrap_err();
    assert!(codes::SESSION_SUPERSEDED.is(&err));
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 1);
    assert_eq!(upstream.renew_calls.load(AtomicOrdering::SeqCst), 1);

    // 2. Retrying with the SAME Idempotency-Key succeeds on the renewed session.
    let ok = core
        .execute_unsafe_rpc("one", "k-renew", &req)
        .await
        .unwrap();
    assert_eq!(ok.reply_bytes, 2);
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);

    // 3. A second retry with the same key after success is refused without re-firing.
    let again = core
        .execute_unsafe_rpc("one", "k-renew", &req)
        .await
        .unwrap_err();
    assert_eq!(
        UnsafeRpcAlreadySubmitted::find(&again).map(|e| e.prior_state()),
        Some(UnsafeRpcPriorState::Completed)
    );
    assert_eq!(upstream.calls.load(AtomicOrdering::SeqCst), 2);
}

#[tokio::test]
async fn before_submit_guard_allows_cookie_rotation_but_refuses_key_change_and_signout() {
    let dir = tempfile::tempdir().unwrap();
    let upstream = StubUpstream::new(vec![]);
    let core = setup_account(dir.path(), upstream);
    let fence = core.session_fence("one").unwrap();

    // 1. Concurrent cookie-only update (e.g. background sync) must still allow submission.
    let mut rotated_cookie = core.account_state("one").unwrap();
    rotated_cookie.cookie = vec![0x5a; 15];
    core.save_state("one", &rotated_cookie).unwrap();
    let guard = core.make_unsafe_rpc_before_submit("one", &fence);
    assert!(
        tokio::task::spawn_blocking(guard).await.unwrap().is_ok(),
        "cookie-only rotation should not reject before_submit"
    );

    // 2. Credential rotation (session_key change) must refuse submission before bytes go out.
    let mut rotated_keys = rotated_cookie.clone();
    rotated_keys.session_key = vec![0x7b; 16];
    core.save_state("one", &rotated_keys).unwrap();
    let guard = core.make_unsafe_rpc_before_submit("one", &fence);
    let key_err = tokio::task::spawn_blocking(guard)
        .await
        .unwrap()
        .unwrap_err();
    assert!(is_pre_submit(&key_err));
    assert!(codes::SESSION_SUPERSEDED.is_in(&key_err));

    // 3. Sign-out (desired != connected / logged-out) must refuse submission before bytes go out.
    let fresh_fence = core.session_fence("one").unwrap();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let guard = core.make_unsafe_rpc_before_submit("one", &fresh_fence);
    let signout_err = tokio::task::spawn_blocking(guard)
        .await
        .unwrap()
        .unwrap_err();
    assert!(is_pre_submit(&signout_err));
    assert!(codes::SESSION_SUPERSEDED.is_in(&signout_err));
}
