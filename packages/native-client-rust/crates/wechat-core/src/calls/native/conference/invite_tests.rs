use super::*;
use crate::call_types::{CallAudioFormat, CallCommand, CallEvent, CallReadyScope};
use base64::{engine::general_purpose::STANDARD, Engine};
use wechat_protocol::wire::{SyncBatch, SyncCommand};

struct InviteFixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    backend: Arc<NativeCallBackend>,
}

impl InviteFixture {
    fn new(host: Option<Arc<dyn TestCallIo>>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
        let core = Core::new(store.clone(), None).unwrap();
        store.create_account("one").unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let state = AccountState {
            schema: 1,
            device: wechat_protocol::DeviceProfile::generate("Synthetic Linux".into()).unwrap(),
            uin: 1,
            own_username: "self-one".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: {
                let mut snapshot = wechat_protocol::AuthSnapshot::default();
                snapshot.response = p::message(&[p::bytes(1, &[8, 0]), p::uint(2, 0)]).unwrap();
                snapshot
            },
            long_host: "synthetic-unused.weixin.qq.com".into(),
            short_host: "synthetic-unused.weixin.qq.com".into(),
        };
        core.save_state("one", &state).unwrap();
        assert!(core.call_authority("one").is_ok());
        let mut backend = NativeCallBackend::new(Arc::downgrade(&core));
        Arc::get_mut(&mut backend.inner)
            .unwrap()
            .config
            .conference_join_profile = true;
        Arc::get_mut(&mut backend.inner).unwrap().test_io = host;
        let backend = Arc::new(backend);
        Core::configure_calls(&core, backend.clone()).unwrap();
        // Stage an empty initial catchup batch so subsequent batches run as live sync.
        core.commit_sync_batch(
            "one",
            SyncBatch {
                code: 0,
                flags: 0,
                cursor: vec![1],
                commands: vec![],
                continuation: false,
            },
        )
        .unwrap();
        Self {
            _temp: temp,
            core,
            backend,
        }
    }

    fn stage_add_msg(&self, from: &str, xml: &str, server_id: u64, cursor: u8) {
        let now = chrono::Utc::now().timestamp() as u64;
        let payload = p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, from.as_bytes())),
            p::bytes(3, &p::bytes(1, b"self-one")),
            p::uint(4, 10002),
            p::bytes(5, &p::bytes(1, xml.as_bytes())),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, now),
            p::uint(12, server_id),
        ])
        .unwrap();
        self.core
            .commit_sync_batch(
                "one",
                SyncBatch {
                    code: 0,
                    flags: 0,
                    cursor: vec![cursor],
                    commands: vec![SyncCommand { id: 5, payload }],
                    continuation: false,
                },
            )
            .unwrap();
    }
}

fn mobile_invite_carrier(group_id: &str, room: u64, room_type: u64, caller: &str) -> Vec<u8> {
    // Matches official Linux 4.1.13.26 outer VoIPMtInviteMsg (f1..=f7, no f8) and
    // Android 8.0.80 voice/video invites with omitted member_id=0 and trailing
    // unknown fields across all three protobuf layers.
    let inner = p::message(&[
        p::uint(1, room),
        p::uint(2, room + 1),
        p::uint(4, room_type),
        p::bytes(5, b"caller-open"),
        p::bytes(6, b"callee-open"),
        p::bytes(7, caller.as_bytes()),
        p::bytes(8, b"self-one"),
        p::bytes(10, b"wechat"),
        p::bytes(11, b"voip-mt"),
        p::bytes(13, group_id.as_bytes()),
        p::uint(14, 1),
    ])
    .unwrap();
    let envelope = p::message(&[p::uint(1, 2), p::bytes(2, &inner), p::uint(9, 7)]).unwrap();
    p::message(&[
        p::bytes(1, group_id.as_bytes()),
        p::uint(2, room),
        p::bytes(3, b"mobile-ctx"),
        p::bytes(6, &envelope),
        p::uint(11, 9),
    ])
    .unwrap()
}

fn mobile_cancel_carrier(room: u64) -> Vec<u8> {
    let inner = p::message(&[
        p::uint(1, room),
        p::uint(2, room + 1),
        p::uint(3, 0),
        p::uint(4, 2),
    ])
    .unwrap();
    let envelope = p::message(&[p::uint(1, 3), p::bytes(2, &inner)]).unwrap();
    p::message(&[p::uint(1, room), p::bytes(2, &envelope)]).unwrap()
}

fn mobile_invite_xml(family: &str, carrier: &[u8]) -> String {
    let encoded = STANDARD.encode(carrier);
    let wrapped = format!("\n  {}\r\n  {}\n", &encoded[..16], &encoded[16..]);
    format!(
        "<sysmsg type='{family}' extra='1'>\
         <multitalk_mode>1</multitalk_mode>\
         <voipmt version='2'>\
         <banner>opaque</banner>\
         <invite>{wrapped}</invite>\
         <tipsbar>opaque</tipsbar>\
         </voipmt>\
         </sysmsg>"
    )
}

async fn next_conference_event(
    events: &mut tokio::sync::mpsc::Receiver<CallEvent>,
) -> Vec<CallConferenceInvitation> {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match events.recv().await.expect("call event stream closed") {
                CallEvent::ConferenceInvitations { invitations } => return invitations,
                _ => continue,
            }
        }
    })
    .await
    .expect("timed out waiting for conference.invitations event")
}

struct JoinBoundaryHost {
    routes: Mutex<Vec<CallHostRoute>>,
}

impl TestCallIo for JoinBoundaryHost {
    fn call(
        &self,
        state: &mut AccountState,
        route: CallHostRoute,
        _: &[u8],
        handoff: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        self.routes.lock().unwrap().push(route);
        if route == CallHostRoute::ConferenceJoin {
            return Err(CallRpcNotSubmitted.into());
        }
        ensure!(route == CallHostRoute::AppAuth, "Unexpected route");
        handoff()?;
        state.cookie = b"joined-cookie".to_vec();
        let auth = p::message(&[p::bytes(9, b"synthetic-server"), p::uint(11, 1)])?;
        let unify = p::message(&[p::bytes(2, &auth), p::bytes(3, &p::uint(1, 17))])?;
        let inner = p::message(&[p::bytes(1, &[8, 0]), p::bytes(2, &unify)])?;
        p::message(&[p::bytes(1, &[8, 0]), p::bytes(2, &inner)])
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mobile_conference_invite_emits_on_socket_current_joins_and_cancels() {
    let host = Arc::new(JoinBoundaryHost {
        routes: Mutex::new(vec![]),
    });
    let f = InviteFixture::new(Some(host.clone()));
    let service = f.core.call_service("one").unwrap();
    let mut client = service
        .connect_with_protocol("one", "mobile-repro", true, 3)
        .await
        .unwrap();
    service
        .command(
            &client.client_id,
            CallCommand::Ready {
                request_id: "ready".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: None,
                scope: Some(CallReadyScope::All),
            },
        )
        .await
        .unwrap();

    // Mobile-initiated voice group call: non-@chatroom FromUserName, no sender
    // prefix, <multitalk_mode> + <banner>/<tipsbar> siblings, line-wrapped base64,
    // no outer f8, room_type=2, omitted member_id=0, unknown protobuf fields.
    let carrier = mobile_invite_carrier("test@chatroom", 42, 2, "caller");
    let xml = mobile_invite_xml("voipmt", &carrier);
    f.stage_add_msg("caller", &xml, 1001, 2);

    let emitted = next_conference_event(&mut client.events).await;
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].group_id, "test@chatroom");
    assert_eq!(emitted[0].caller_id, "caller");
    assert_eq!(emitted[0].revision, 1);

    let snapshot = service.current("one", "mobile-repro").await.unwrap();
    assert_eq!(snapshot.conference_invitations, emitted);

    // Non-@chatroom <cancelinvite> without sender prefix withdraws the invitation
    // and emits an empty list on the socket and /calls/current.
    let cancel_xml = format!(
        "<sysmsg type='voipmt'><voipmt><cancelinvite>{}</cancelinvite></voipmt></sysmsg>",
        STANDARD.encode(mobile_cancel_carrier(42))
    );
    f.stage_add_msg("caller", &cancel_xml, 1002, 3);
    let withdrawn = next_conference_event(&mut client.events).await;
    assert!(withdrawn.is_empty());
    assert!(service
        .current("one", "mobile-repro")
        .await
        .unwrap()
        .conference_invitations
        .is_empty());

    // A fresh invite for a new room can be claimed via CallCommand::Join and
    // reaches AppAuth -> ConferenceJoin (CGI 14754).
    let carrier2 = mobile_invite_carrier("test@chatroom", 44, 2, "caller");
    f.stage_add_msg("caller", &mobile_invite_xml("voipmt", &carrier2), 1003, 4);
    let emitted2 = next_conference_event(&mut client.events).await;
    assert_eq!(emitted2.len(), 1);
    service
        .command(
            &client.client_id,
            CallCommand::Join {
                request_id: "join".into(),
                invitation_id: emitted2[0].invitation_id.clone(),
                invitation_revision: emitted2[0].revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let done = f
                .backend
                .inner
                .active
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|worker| worker.done.lock().unwrap().is_some());
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        *host.routes.lock().unwrap(),
        [CallHostRoute::AppAuth, CallHostRoute::ConferenceJoin]
    );
}

#[tokio::test]
async fn prefixless_chatroom_ilinkvoip_mt_and_drop_diagnostics_behave_accurately() {
    let f = InviteFixture::new(None);
    let service = f.core.call_service("one").unwrap();

    // Prefixless @chatroom <sysmsg type="voipmt"> succeeds.
    let carrier1 = mobile_invite_carrier("group1@chatroom", 50, 2, "caller");
    f.stage_add_msg(
        "group1@chatroom",
        &mobile_invite_xml("voipmt", &carrier1),
        2001,
        2,
    );
    // <sysmsg type="ilinkvoip"> carrying voip-mt / wechat_group_id routes to conference.
    let carrier2 = mobile_invite_carrier("group2@chatroom", 52, 1, "caller");
    f.stage_add_msg(
        "caller",
        &mobile_invite_xml("ilinkvoip", &carrier2),
        2002,
        3,
    );
    let current = service.current("one", "diag").await.unwrap();
    assert_eq!(current.conference_invitations.len(), 2);

    // Non-@chatroom <sysmsg type="ilinkvoip"><voipmt><cancel> (even with
    // proto3-omitted member_id) withdraws the matching ilinkvoip conference invite.
    let ilink_cancel_inner = p::message(&[p::uint(1, 52), p::uint(2, 53), p::uint(4, 2)]).unwrap();
    let ilink_cancel_env = p::message(&[p::uint(1, 3), p::bytes(2, &ilink_cancel_inner)]).unwrap();
    let ilink_cancel = p::message(&[p::uint(1, 52), p::bytes(2, &ilink_cancel_env)]).unwrap();
    let ilink_cancel_xml = format!(
        "<sysmsg type='ilinkvoip'><voipmt><cancel>{}</cancel></voipmt></sysmsg>",
        STANDARD.encode(ilink_cancel)
    );
    f.stage_add_msg("caller", &ilink_cancel_xml, 2003, 4);
    let after_cancel = service.current("one", "diag").await.unwrap();
    assert_eq!(after_cancel.conference_invitations.len(), 1);
    assert_eq!(
        after_cancel.conference_invitations[0].group_id,
        "group1@chatroom"
    );

    // Mismatched @chatroom header vs group_id is dropped with context_mismatch.
    let carrier3 = mobile_invite_carrier("group3@chatroom", 54, 2, "caller");
    f.stage_add_msg(
        "wrong@chatroom",
        &mobile_invite_xml("voipmt", &carrier3),
        2004,
        5,
    );
    // Mismatched transport prefix is dropped with source_sender_mismatch.
    let spoofed = format!("imposter:\n{}", mobile_invite_xml("voipmt", &carrier3));
    f.stage_add_msg("group3@chatroom", &spoofed, 2005, 6);
    // Unparseable voipmt XML is dropped with decode_failed.
    f.stage_add_msg(
        "caller",
        "<sysmsg type='voipmt'><voipmt><invite>not-base64!!!</invite></voipmt></sysmsg>",
        2006,
        7,
    );
    // Unrelated malformed sysmsg mentioning type='voipmt' inside body text does
    // not falsely increment CallNotificationDropped.
    f.stage_add_msg(
        "caller",
        "<sysmsg type='other'><text>type='voipmt' <unclosed</text></sysmsg>",
        2007,
        8,
    );

    let counts = f.core.sync_counts();
    assert_eq!(
        counts.get(&crate::SyncWork::CallNotificationDropped {
            family: "voipmt",
            reason: "context_mismatch",
        }),
        Some(&1)
    );
    assert_eq!(
        counts.get(&crate::SyncWork::CallNotificationDropped {
            family: "voipmt",
            reason: "source_sender_mismatch",
        }),
        Some(&1)
    );
    assert_eq!(
        counts.get(&crate::SyncWork::CallNotificationDropped {
            family: "voipmt",
            reason: "decode_failed",
        }),
        Some(&1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_conference_invitation_broadcasts_empty_list_on_maintenance() {
    let f = InviteFixture::new(None);
    let service = f.core.call_service("one").unwrap();
    let mut client = service
        .connect_with_protocol("one", "expiry", true, 3)
        .await
        .unwrap();

    let now = chrono::Utc::now().timestamp() as u64;
    let carrier = mobile_invite_carrier("test@chatroom", 60, 2, "caller");
    let xml = mobile_invite_xml("voipmt", &carrier);
    let original = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::bytes(1, b"caller")),
        p::bytes(3, &p::bytes(1, b"self-one")),
        p::uint(4, 10002),
        p::bytes(5, &p::bytes(1, xml.as_bytes())),
        p::uint(6, 0),
        p::uint(7, 0),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, now),
        p::uint(12, 60),
    ])
    .unwrap();
    let message = wechat_protocol::wire::decode_add_message(&original, "self-one").unwrap();
    let control = wechat_protocol::calls::system_message::decode_system_control(&message)
        .unwrap()
        .unwrap();
    let note = Arc::new(IncomingNotification {
        lease: f.core.call_authority("one").unwrap(),
        receipt_id: "expiry-test".into(),
        source_created_at: now,
        received_at_unix_ms: now * 1000,
        own_username: "self-one".into(),
        caller_username: "caller".into(),
        original_message: original.into(),
        control: crate::calls::notifications::IncomingControl::ILink(Box::new(control)),
        core: Arc::downgrade(&f.core),
        header_from: "caller".into(),
    });
    service.observe_conference(note, Duration::from_millis(200));

    let emitted = next_conference_event(&mut client.events).await;
    assert_eq!(emitted.len(), 1);
    // Without any further sync events, maintenance() must broadcast the empty
    // list once the invitation's TTL passes.
    let expired = next_conference_event(&mut client.events).await;
    assert!(expired.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conference_invitation_survives_listener_disconnect_and_reconnect_and_can_join() {
    let host = Arc::new(JoinBoundaryHost {
        routes: Mutex::new(vec![]),
    });
    let f = InviteFixture::new(Some(host.clone()));
    let service = f.core.call_service("one").unwrap();
    let mut client1 = service
        .connect_with_protocol("one", "conf-c1", true, 3)
        .await
        .unwrap();
    service
        .command(
            &client1.client_id,
            CallCommand::Ready {
                request_id: "ready-1".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: None,
                scope: Some(CallReadyScope::All),
            },
        )
        .await
        .unwrap();

    let carrier = mobile_invite_carrier("reconnect@chatroom", 77, 2, "caller");
    f.stage_add_msg("caller", &mobile_invite_xml("voipmt", &carrier), 3001, 2);
    let emitted = next_conference_event(&mut client1.events).await;
    assert_eq!(emitted.len(), 1);

    // Conference invitations live in Inner.conferences without a pre-answer
    // actor or listener-readiness check, so dropping the sole listener keeps
    // the invitation available for a reconnecting client to join.
    service.disconnect(&client1.client_id).await;
    drop(client1);

    let between = service.current("one", "between").await.unwrap();
    assert_eq!(between.conference_invitations, emitted);

    let mut client2 = service
        .connect_with_protocol("one", "conf-c2", true, 3)
        .await
        .unwrap();
    let hello_invitations = match client2.events.recv().await {
        Some(CallEvent::Hello {
            conference_invitations,
            ..
        }) => conference_invitations,
        _ => panic!("expected Hello on reconnect"),
    };
    assert_eq!(hello_invitations, emitted);

    service
        .command(
            &client2.client_id,
            CallCommand::Ready {
                request_id: "ready-2".into(),
                ready: true,
                format: CallAudioFormat::default(),
                video: None,
                scope: Some(CallReadyScope::All),
            },
        )
        .await
        .unwrap();
    service
        .command(
            &client2.client_id,
            CallCommand::Join {
                request_id: "join-after-reconnect".into(),
                invitation_id: emitted[0].invitation_id.clone(),
                invitation_revision: emitted[0].revision,
                camera_enabled: None,
                muted: None,
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let done = f
                .backend
                .inner
                .active
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|worker| worker.done.lock().unwrap().is_some());
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        *host.routes.lock().unwrap(),
        [CallHostRoute::AppAuth, CallHostRoute::ConferenceJoin]
    );
}
