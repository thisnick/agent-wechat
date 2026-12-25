use super::*;

fn device() -> DeviceProfile {
    DeviceProfile {
        device_id: vec![b'A'; 16],
        device_type: "UnifiedPCLinux x86_64".into(),
        client_version: -227271398,
    }
}
pub(super) fn login(engine: &Engine, account: &str) -> Session {
    let challenge = engine
        .request(Request::StartLogin {
            account: account.into(),
            device: device(),
            computer_name: "Synthetic computer".into(),
            saved: false,
        })
        .unwrap();
    engine
        .control(Control::Login {
            account: account.into(),
            status: LoginStatus::Approved,
        })
        .unwrap();
    let reply = engine
        .request(Request::CompleteLogin {
            challenge: challenge["id"].as_str().unwrap().into(),
        })
        .unwrap();
    let reply: Authorization = serde_json::from_value(reply).unwrap();
    Session {
        account: account.into(),
        generation: u64::from_le_bytes(reply.state.cookie.as_slice().try_into().unwrap()),
    }
}
fn send(session: &Session, client_id: u32) -> Request {
    Request::SendText {
        session: Session {
            account: session.account.clone(),
            generation: session.generation,
        },
        destination: "sim_mei".into(),
        content: "Synthetic send".into(),
        created_at: INITIAL_TIME,
        client_id,
    }
}
fn refreshed_contact(
    engine: &Engine,
    session: &Session,
    username: &str,
) -> wechat_protocol::ContactRecord {
    let ids = vec![username.to_owned()];
    let bytes: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::Contacts {
                session: session.clone(),
                ids: ids.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    let mut reply = wechat_protocol::wire::decode_contacts(&bytes, &ids).unwrap();
    assert_eq!(reply.contacts.len(), 1);
    reply.contacts.remove(0)
}
fn mutate_group(
    engine: &Engine,
    session: &Session,
    request: &wechat_protocol::GroupRpc,
) -> wechat_protocol::GroupMutationReply {
    let bytes: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::GroupMutation {
                session: session.clone(),
                request: request.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    let requested = if request.cgi == 119 {
        vec!["sim_mei".into(), "sim_daniel".into()]
    } else {
        vec![]
    };
    wechat_protocol::decode_group_mutation(request, &bytes, &requested).unwrap()
}
#[test]
fn group_messages_name_their_sender_and_direct_messages_take_none() {
    let scratch = wechat_platform::private_tempdir("simulator-envelope-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let state = authorization("personal", session.generation, device()).unwrap();
    let create = wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Create {
            members: vec!["sim_mei".into(), "sim_daniel".into()],
            name: Some("Envelope regression group".into()),
        },
        false,
    )
    .unwrap();
    let room = mutate_group(&engine, &session, &create[0])
        .group_id
        .unwrap();
    let text = |peer: &str, sender: Option<&str>| {
        engine.control(Control::Inbound {
            account: "personal".into(),
            peer: peer.into(),
            body: "Envelope check".into(),
            self_sent: false,
            notify: true,
            sender: sender.map(Into::into),
            reply_to: None,
            partial: None,
        })
    };
    let media = |sender: Option<&str>| {
        engine.control(Control::ReceiveMedia {
            account: "personal".into(),
            peer: room.clone(),
            kind: "image".into(),
            sender: sender.map(Into::into),
            reply_to: None,
            self_sent: false,
        })
    };
    // A group message without a sender would stall the hub's projection.
    assert!(text(&room, None).is_err());
    assert!(text(&room, Some("stranger")).is_err());
    assert!(text("sim_mei", Some("sim_daniel")).is_err());
    assert!(media(None).is_err());
    text(&room, Some("sim_mei")).unwrap();
    text("sim_mei", None).unwrap();
    media(Some("sim_daniel")).unwrap();
    let db = engine.db.lock().unwrap();
    let payloads: Vec<Vec<u8>> = db
        .prepare("SELECT command FROM messages WHERE account='personal' ORDER BY sequence")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|raw| {
            serde_json::from_str::<SyncCommand>(&raw.unwrap())
                .unwrap()
                .payload
        })
        .collect();
    let holds = |needle: &[u8]| {
        payloads
            .iter()
            .filter(|payload| payload.windows(needle.len()).any(|part| part == needle))
            .count()
    };
    assert_eq!(holds(b"sim_mei:\nEnvelope check"), 1);
    assert_eq!(holds(b"sim_daniel:\n<msg>"), 1);
    // The direct message carries only its text.
    assert_eq!(holds(b"Envelope check"), 2);
}
#[test]
fn pinning_round_trips_through_contact_refresh_and_preserves_notification_preferences() {
    use wechat_protocol::{contact_notification_request, contact_pinning_requests};

    let scratch = wechat_platform::private_tempdir("simulator-pinning-").unwrap();
    let path = scratch.path().join("remote.sqlite");
    let engine = Engine::open(&path).unwrap();
    let session = login(&engine, "personal");
    let other = login(&engine, "work");
    let state = authorization("personal", session.generation, device()).unwrap();
    let create = wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Create {
            members: vec!["sim_mei".into(), "sim_daniel".into()],
            name: Some("Pin regression group".into()),
        },
        false,
    )
    .unwrap();
    let room = mutate_group(&engine, &session, &create[0])
        .group_id
        .unwrap();
    for username in ["sim_mei", room.as_str()] {
        let group = username.ends_with("@chatroom");
        for (muted, pinned) in [(true, false), (false, true)] {
            let contact = refreshed_contact(&engine, &session, username);
            let requests = if group {
                wechat_protocol::group_mutation_requests(
                    &state,
                    &wechat_protocol::GroupMutation::Mute {
                        thread_id: username.into(),
                        muted,
                    },
                    false,
                )
                .unwrap()
            } else {
                vec![contact_notification_request(&contact, muted).unwrap()]
            };
            for request in requests {
                assert!(mutate_group(&engine, &session, &request).accepted);
            }
            let contact = refreshed_contact(&engine, &session, username);
            let fields = p::decode(&contact.raw).unwrap();
            assert_eq!(p::scalar(&fields, 82).unwrap(), u64::MAX);
            assert_eq!(p::scalar(&fields, 83).unwrap(), 0);
            assert_eq!(p::scalar(&fields, 8).unwrap() & 0x800 != 0, pinned);
            if group {
                assert_eq!(p::scalar(&fields, 17).unwrap() == 0, muted);
            } else {
                assert_eq!(p::scalar(&fields, 8).unwrap() & 0x200 != 0, muted);
            }
            let requests = contact_pinning_requests(&contact, !pinned).unwrap();
            assert_eq!(requests.len(), 1);
            assert!(mutate_group(&engine, &session, &requests[0]).accepted);
            let contact = refreshed_contact(&engine, &session, username);
            let fields = p::decode(&contact.raw).unwrap();
            assert_eq!(p::scalar(&fields, 8).unwrap() & 0x800 != 0, !pinned);
            if group {
                assert_eq!(p::scalar(&fields, 17).unwrap() == 0, muted);
            } else {
                assert_eq!(p::scalar(&fields, 8).unwrap() & 0x200 != 0, muted);
            }
        }
    }
    let fields = p::decode(&refreshed_contact(&engine, &other, "sim_mei").raw).unwrap();
    assert_eq!(p::scalar(&fields, 8).unwrap(), 1);

    let contact = refreshed_contact(&engine, &session, "sim_mei");
    let request = contact_pinning_requests(&contact, true).unwrap().remove(0);
    engine
        .control(Control::GroupFault {
            account: "personal".into(),
            fault: GroupFault::LostAcknowledgment,
        })
        .unwrap();
    assert!(engine
        .request(Request::GroupMutation {
            session: session.clone(),
            request
        })
        .is_err());
    drop(engine);
    let engine = Engine::open(&path).unwrap();
    let contact = refreshed_contact(&engine, &session, "sim_mei");
    assert_eq!(
        p::scalar(&p::decode(&contact.raw).unwrap(), 8).unwrap(),
        2049
    );
    let request = contact_pinning_requests(&contact, false).unwrap().remove(0);
    engine
        .control(Control::GroupFault {
            account: "personal".into(),
            fault: GroupFault::Reject,
        })
        .unwrap();
    assert!(!mutate_group(&engine, &session, &request).accepted);
    let contact = refreshed_contact(&engine, &session, "sim_mei");
    assert_eq!(
        p::scalar(&p::decode(&contact.raw).unwrap(), 8).unwrap(),
        2049
    );
}

#[test]
fn saved_login_fault_refuses_only_saved_sign_ins_until_cleared() {
    let scratch = wechat_platform::private_tempdir("simulator-saved-login-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let start = |saved| {
        engine.request(Request::StartLogin {
            account: "personal".into(),
            device: device(),
            computer_name: "Synthetic computer".into(),
            saved,
        })
    };
    engine
        .control(Control::SavedLoginFault {
            account: "personal".into(),
            code: Some(-999),
        })
        .unwrap();
    let error = start(true).unwrap_err();
    assert_eq!(
        error.downcast_ref::<SavedLoginRefused>(),
        Some(&SavedLoginRefused(-999))
    );
    assert_eq!(error.to_string(), SAVED_LOGIN_REFUSED);
    // A QR sign-in still issues a challenge with a code to scan.
    let qr = start(false).unwrap();
    assert!(!qr["qr_png"].as_array().unwrap().is_empty());
    engine
        .control(Control::SavedLoginFault {
            account: "personal".into(),
            code: None,
        })
        .unwrap();
    assert!(start(true).is_ok());
}

#[test]
fn synthetic_qr_png_round_trips_through_an_independent_decoder() {
    for id in ["sim-personal-1", "sim-account-with-a-long-name-100"] {
        let png = qr_png(id).unwrap();
        let image = image::load_from_memory(&png).unwrap().to_luma8();
        assert_eq!(image.width(), image.height());
        let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
            image.width() as usize,
            image.height() as usize,
            |x, y| image.get_pixel(x as u32, y as u32).0[0],
        );
        let grids = prepared.detect_grids();
        assert_eq!(grids.len(), 1);
        assert_eq!(
            grids[0].decode().unwrap().1,
            format!("agentwechat-simulator:login:{id}")
        );
        assert_eq!(image.get_pixel(0, 0).0, [255]);
    }
    assert_ne!(qr_png("first").unwrap(), qr_png("second").unwrap());
}
#[test]
fn remote_acceptance_survives_lost_acknowledgment_and_service_restart() {
    let scratch = wechat_platform::private_tempdir("simulator-persistence-").unwrap();
    let path = scratch.path().join("remote.sqlite");
    let engine = Engine::open(&path).unwrap();
    let session = login(&engine, "personal");
    let initial_head = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    engine
        .control(Control::SendFault {
            account: "personal".into(),
            fault: SendFault::LostAcknowledgment,
            service_code: None,
        })
        .unwrap();
    assert!(engine.request(send(&session, 123)).is_err());
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
        1
    );
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["head"],
        initial_head
    );
    drop(engine);
    let engine = Engine::open(&path).unwrap();
    let replay = engine.request(send(&session, 123)).unwrap();
    assert_eq!(replay["accepted"], true);
    engine
        .control(Control::EchoSend {
            account: "personal".into(),
            client_id: 123,
        })
        .unwrap();
    let echoed = engine
        .request(Request::Sync {
            session: Session {
                account: session.account.clone(),
                generation: session.generation,
            },
            cursor: encode_cursor(initial_head).unwrap(),
        })
        .unwrap();
    assert_eq!(echoed["commands"].as_array().unwrap().len(), 1);
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
        1
    );
    engine
        .control(Control::SendFault {
            account: "personal".into(),
            fault: SendFault::Reject,
            service_code: Some(-24),
        })
        .unwrap();
    let rejected = engine.request(send(&session, 124)).unwrap();
    assert_eq!(rejected["accepted"], false);
    assert_eq!(rejected["service_code"], -24);
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
        1
    );

    // SendFault with a specific service_code also rejects Request::SendPat with that code.
    engine
        .control(Control::SendFault {
            account: "personal".into(),
            fault: SendFault::Reject,
            service_code: Some(-24),
        })
        .unwrap();
    let rejected_pat = engine
        .request(Request::SendPat {
            session: Session {
                account: session.account.clone(),
                generation: session.generation,
            },
            chat: "sim_mei".into(),
            patted: "sim_mei".into(),
            client_id: "sim_mei_125".into(),
        })
        .unwrap();
    assert_eq!(rejected_pat["accepted"], false);
    assert_eq!(rejected_pat["service_code"], -24);

    // GroupNotice delivers a group-named type-10002 sysmsgtemplate command via sync.
    let room = "simroom_notice@chatroom";
    engine
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO groups(account,room,name,members) VALUES('personal',?1,'Notice','[\"sim_mei\"]')",
            [room],
        )
        .unwrap();
    let before_notice = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    let delivered = engine
        .control(Control::GroupNotice(GroupNoticeControl {
            account: "personal".into(),
            room: room.into(),
            template_type: "tmpl_type_profile".into(),
            template: "\"$username$\" changed the group name to \"$remark$\"".into(),
            pc_plain: None,
            links_xml: Some(
                "<link name=\"username\" type=\"link_profile\"><memberlist>\
                 <member><username>sim_mei</username><nickname><![CDATA[Mei]]></nickname></member>\
                 </memberlist></link>\
                 <link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Hikes]]></plain></link>"
                    .into(),
            ),
            notify: true,
        }))
        .unwrap();
    assert_eq!(delivered["ok"], true);
    let synced = engine
        .request(Request::Sync {
            session: Session {
                account: session.account.clone(),
                generation: session.generation,
            },
            cursor: encode_cursor(before_notice).unwrap(),
        })
        .unwrap();
    let commands = synced["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 1);
    let payload: Vec<u8> = serde_json::from_value(commands[0]["payload"].clone()).unwrap();
    let msg = wechat_protocol::wire::decode_add_message(&payload, "sim_personal").unwrap();
    assert_eq!(msg.message_type, 10002);
    assert_eq!(msg.peer, room);
    let text = std::str::from_utf8(&msg.content).unwrap();
    assert!(text.starts_with(&format!("{room}:\n<sysmsg type=\"sysmsgtemplate\">")));
}

#[test]
fn text_source_survives_synthetic_echo_and_idempotency_checks() {
    let scratch = wechat_platform::private_tempdir("simulator-mention-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let before = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    let source =
        "<msgsource><atuserlist>sim_mei</atuserlist><alnode><fr>1</fr></alnode></msgsource>";
    let content = "😀 Hi @Mei Chen\u{2005}!";
    let send = |source: &str| Request::SendTextWithSource {
        session: session.clone(),
        destination: "sim_mei".into(),
        content: content.into(),
        created_at: INITIAL_TIME,
        client_id: 778,
        source: source.into(),
    };
    let accepted = engine.request(send(source)).unwrap();
    assert_eq!(accepted["accepted"], true);
    assert_eq!(engine.request(send(source)).unwrap(), accepted);
    assert!(engine.request(send("<msgsource/>")).is_err());
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
        1
    );
    engine
        .control(Control::EchoSend {
            account: "personal".into(),
            client_id: 778,
        })
        .unwrap();
    let batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session,
                cursor: encode_cursor(before).unwrap(),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(batch.commands.len(), 1);
    let message =
        wechat_protocol::wire::decode_add_message(&batch.commands[0].payload, &own("personal"))
            .unwrap();
    assert_eq!(message.message_type, 1);
    assert_eq!(message.content_text.as_deref(), Some(content));
    assert_eq!(message.msgsource.as_deref(), Some(source.as_bytes()));
}

#[test]
fn quoted_sends_keep_application_type_on_echo_and_do_not_replay_as_plain_text() {
    let scratch = wechat_platform::private_tempdir("simulator-quote-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let before = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    let xml = "<msg><appmsg><title>A reply</title><type>57</type><refermsg><type>1</type><svrid>123</svrid><content>Original</content></refermsg></appmsg></msg>";
    let quote = || Request::SendQuote {
        session: session.clone(),
        destination: "sim_mei".into(),
        content: xml.into(),
        created_at: INITIAL_TIME,
        client_id: 777,
        source: None,
    };
    let accepted = engine.request(quote()).unwrap();
    assert_eq!(accepted["accepted"], true);
    assert_eq!(engine.request(quote()).unwrap(), accepted);
    assert!(engine
        .request(Request::SendText {
            session: session.clone(),
            destination: "sim_mei".into(),
            content: xml.into(),
            created_at: INITIAL_TIME,
            client_id: 777
        })
        .is_err());
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["acceptedSends"],
        1
    );
    engine
        .control(Control::EchoSend {
            account: "personal".into(),
            client_id: 777,
        })
        .unwrap();
    let batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session,
                cursor: encode_cursor(before).unwrap(),
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(batch.commands.len(), 1);
    let message =
        wechat_protocol::wire::decode_add_message(&batch.commands[0].payload, &own("personal"))
            .unwrap();
    assert_eq!(message.message_type, 49);
    assert_eq!(message.content_text.as_deref(), Some(xml));
}
#[test]
fn named_fixture_ids_timestamps_and_cursors_are_reproducible() {
    let mut snapshots = vec![];
    for _ in 0..2 {
        let scratch = wechat_platform::private_tempdir("simulator-determinism-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let batch = engine
            .request(Request::Sync {
                session,
                cursor: vec![],
            })
            .unwrap();
        snapshots.push(batch);
    }
    assert_eq!(snapshots[0], snapshots[1]);
}
#[test]
fn clock_expiry_revocation_and_lost_notifications_do_not_need_wall_clock_sleeps() {
    let scratch = wechat_platform::private_tempdir("simulator-clock-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let challenge = engine
        .request(Request::StartLogin {
            account: "personal".into(),
            device: device(),
            computer_name: "Synthetic computer".into(),
            saved: false,
        })
        .unwrap();
    engine.control(Control::Advance { seconds: 121 }).unwrap();
    assert_eq!(
        engine
            .request(Request::PollLogin {
                challenge: challenge["id"].as_str().unwrap().into()
            })
            .unwrap()["status"],
        "expired"
    );
    let session = login(&engine, "personal");
    let before = engine.snapshot().unwrap()["accounts"][0]["notifications"].clone();
    engine
        .control(Control::Inbound {
            account: "personal".into(),
            peer: "sim_mei".into(),
            body: "Missed notification".into(),
            self_sent: false,
            notify: false,
            sender: None,
            reply_to: None,
            partial: None,
        })
        .unwrap();
    assert_eq!(
        engine.snapshot().unwrap()["accounts"][0]["notifications"],
        before
    );
    let batch = engine
        .request(Request::Sync {
            session: Session {
                account: session.account.clone(),
                generation: session.generation,
            },
            cursor: vec![],
        })
        .unwrap();
    assert_eq!(batch["commands"].as_array().unwrap().len(), 6);
    engine
        .control(Control::Revoke {
            account: "personal".into(),
        })
        .unwrap();
    assert!(engine
        .request(Request::Heartbeat {
            session,
            cursor: vec![]
        })
        .is_err());
}

#[test]
fn contact_remark_and_privacy_edits_are_served_by_lookups_and_sync() {
    let scratch = wechat_platform::private_tempdir("simulator-contact-edit-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let mutate = |request: &wechat_protocol::ContactRpc| {
        engine
            .request(Request::ContactMutation {
                session: session.clone(),
                request: request.clone(),
            })
            .map(|reply| serde_json::from_value::<Vec<u8>>(reply).unwrap())
    };
    let remark = |raw: &[u8]| {
        let fields = p::decode(raw).unwrap();
        let remark = p::decode(p::data(&fields, 10).unwrap()).unwrap();
        String::from_utf8(p::data(&remark, 1).unwrap().to_vec()).unwrap()
    };
    let before = refreshed_contact(&engine, &session, "sim_mei");
    assert_eq!(remark(&before.raw), "");
    let rpc = wechat_protocol::contact_remark_request(&before, "Mei (book club)").unwrap();
    let reply = mutate(&rpc).unwrap();
    let decoded = wechat_protocol::decode_group_mutation(
        &wechat_protocol::GroupRpc {
            cgi: rpc.cgi,
            path: rpc.path.clone(),
            body: rpc.body.clone(),
            opcode: Some(2),
        },
        &reply,
        &[],
    )
    .unwrap();
    assert!(decoded.accepted);
    assert_eq!(
        remark(&refreshed_contact(&engine, &session, "sim_mei").raw),
        "Mei (book club)"
    );

    let state = authorization("personal", session.generation, device()).unwrap();
    let head = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    let wanted = wechat_protocol::ContactPrivacySettings {
        chats_only: false,
        hide_my_posts: true,
        hide_their_posts: true,
    };
    let rpc =
        wechat_protocol::contact_privacy_request(&state, "sim_mei", &Default::default(), &wanted)
            .unwrap();
    let reply =
        wechat_protocol::decode_contact_privacy_reply(&rpc, &mutate(&rpc).unwrap()).unwrap();
    assert!(reply.accepted && reply.item_codes == [0, 0]);
    let after = refreshed_contact(&engine, &session, "sim_mei");
    let fields = p::decode(&after.raw).unwrap();
    assert_eq!(p::scalar(&fields, 8).unwrap(), 1 | 0x100 | 0x10000);
    assert_eq!(remark(&after.raw), "Mei (book club)");
    // The change arrives as one full contact update through sync.
    let synced = engine
        .request(Request::Sync {
            session: session.clone(),
            cursor: encode_cursor(head).unwrap(),
        })
        .unwrap();
    assert_eq!(synced["commands"].as_array().unwrap().len(), 1);

    // A remark write copied from a stale record no longer matches the flags.
    let stale = wechat_protocol::contact_remark_request(&before, "Stale").unwrap();
    assert!(mutate(&stale).is_err());
    let cleared = wechat_protocol::contact_remark_request(&after, "").unwrap();
    mutate(&cleared).unwrap();
    assert_eq!(
        remark(&refreshed_contact(&engine, &session, "sim_mei").raw),
        ""
    );
    let group_like = wechat_protocol::contact_remark_request(
        &refreshed_contact(&engine, &session, "filehelper"),
        "No",
    );
    assert!(group_like.map_or(true, |rpc| mutate(&rpc).is_err()));
}

#[test]
fn group_roster_omits_display_name_when_empty_and_includes_it_when_set() {
    let scratch = wechat_platform::private_tempdir("simulator-group-roster-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let state = authorization("personal", session.generation, device()).unwrap();
    let run_group = |action: &wechat_protocol::GroupMutation| -> Vec<u8> {
        let rpcs = wechat_protocol::group_mutation_requests(&state, action, false).unwrap();
        let mut last = vec![];
        for rpc in rpcs {
            let raw = engine
                .request(Request::GroupMutation {
                    session: session.clone(),
                    request: rpc,
                })
                .unwrap();
            last = serde_json::from_value(raw).unwrap();
        }
        last
    };
    let create_reply = run_group(&wechat_protocol::GroupMutation::Create {
        members: vec!["sim_mei".into(), "sim_daniel".into()],
        name: Some("Roster test".into()),
    });
    let room = wechat_protocol::observed_created_group(&create_reply).unwrap();
    let fetch_roster = || {
        let raw: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::Room {
                    session: session.clone(),
                    room: room.clone(),
                })
                .unwrap(),
        )
        .unwrap();
        wechat_protocol::wire::decode_room(&raw, &room).unwrap()
    };

    // Initially no member has a group display name, so wire field 3 is omitted for all.
    let initial = fetch_roster();
    assert!(initial
        .members
        .iter()
        .all(|member| member.room_display_name.is_none()));

    // Setting own display name includes wire field 3 for self only.
    run_group(&wechat_protocol::GroupMutation::MyName {
        group_id: room.clone(),
        display_name: "Team lead".into(),
    });
    let named = fetch_roster();
    let self_member = named
        .members
        .iter()
        .find(|member| member.username == "sim_personal")
        .unwrap();
    assert_eq!(self_member.room_display_name.as_deref(), Some("Team lead"));
    assert!(named
        .members
        .iter()
        .filter(|member| member.username != "sim_personal")
        .all(|member| member.room_display_name.is_none()));

    // Clearing own display name omits wire field 3 again.
    run_group(&wechat_protocol::GroupMutation::MyName {
        group_id: room.clone(),
        display_name: String::new(),
    });
    let cleared = fetch_roster();
    assert!(cleared
        .members
        .iter()
        .all(|member| member.room_display_name.is_none()));
}

#[test]
fn seed_groups_appends_versioned_contacts_and_serves_rosters_and_details() {
    let scratch = wechat_platform::private_tempdir("simulator-seed-groups-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    assert!(engine
        .control(Control::SeedGroups {
            account: "personal".into(),
            count: 0,
        })
        .is_err());
    assert!(engine
        .control(Control::SeedGroups {
            account: "personal".into(),
            count: 201,
        })
        .is_err());
    let seeded = engine
        .control(Control::SeedGroups {
            account: "personal".into(),
            count: 5,
        })
        .unwrap();
    let rooms: Vec<String> = seeded["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(rooms.len(), 5);
    let session = login(&engine, "personal");
    let batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session: session.clone(),
                cursor: vec![],
            })
            .unwrap(),
    )
    .unwrap();
    // 4 base contacts + 1 initial message + 5 seeded group ModContact records.
    assert_eq!(batch.commands.len(), 10);
    for room in &rooms {
        let contact = refreshed_contact(&engine, &session, room);
        let fields = p::decode(&contact.raw).unwrap();
        assert_eq!(p::scalar(&fields, 53).unwrap(), 2);
        assert_eq!(p::scalar(&fields, 64).unwrap(), 2);
        let roster_raw: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::Room {
                    session: session.clone(),
                    room: room.clone(),
                })
                .unwrap(),
        )
        .unwrap();
        let roster = wechat_protocol::wire::decode_room(&roster_raw, room).unwrap();
        assert_eq!(roster.version, 2);
        assert_eq!(roster.members.len(), 3);
        let detail_raw: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::GroupDetail {
                    session: session.clone(),
                    room: room.clone(),
                })
                .unwrap(),
        )
        .unwrap();
        let detail = wechat_protocol::decode_group_detail(&detail_raw, room).unwrap();
        assert_eq!(detail.version, 2);
    }
}

#[test]
fn new_groups_get_the_same_ids_in_every_run() {
    let create_two = || {
        let scratch = wechat_platform::private_tempdir("simulator-group-ids-").unwrap();
        let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
        let session = login(&engine, "personal");
        let state = authorization("personal", session.generation, device()).unwrap();
        let mut rooms = vec![];
        for name in ["First", "Second"] {
            let action = wechat_protocol::GroupMutation::Create {
                members: vec!["sim_mei".into(), "sim_daniel".into()],
                name: Some(name.into()),
            };
            let mut last = vec![];
            for rpc in wechat_protocol::group_mutation_requests(&state, &action, false).unwrap() {
                let raw = engine
                    .request(Request::GroupMutation {
                        session: session.clone(),
                        request: rpc,
                    })
                    .unwrap();
                last = serde_json::from_value(raw).unwrap();
            }
            rooms.push(wechat_protocol::observed_created_group(&last).unwrap());
        }
        rooms
    };
    let first_run = create_two();
    assert_eq!(first_run, create_two());
    assert_ne!(first_run[0], first_run[1]);
    for room in &first_run {
        let hex = room
            .strip_prefix("simroom_")
            .and_then(|rest| rest.strip_suffix("@chatroom"))
            .unwrap();
        assert_eq!(hex.len(), 32);
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

#[test]
fn contact_labels_are_kept_and_a_contacts_labels_come_back_through_sync() {
    use wechat_protocol::contact_labels as labels;
    let scratch = wechat_platform::private_tempdir("simulator-contact-labels-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let state = authorization("personal", session.generation, device()).unwrap();
    let send = |request: wechat_protocol::ContactRpc| {
        engine
            .request(Request::ContactMutation {
                session: session.clone(),
                request,
            })
            .map(|reply| serde_json::from_value::<Vec<u8>>(reply).unwrap())
    };
    let list = || {
        labels::decode_label_list(&send(labels::label_list_request(&state).unwrap()).unwrap())
            .unwrap()
    };
    assert!(list().is_empty());
    let created = labels::decode_added_labels(
        &send(labels::add_labels_request(&state, &["Work", "Family"]).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(
        created
            .iter()
            .map(|l| (l.id, l.name.as_str()))
            .collect::<Vec<_>>(),
        [(1, "Work"), (2, "Family")]
    );
    // A name already in the list is refused.
    assert!(send(labels::add_labels_request(&state, &["Work"]).unwrap()).is_err());
    labels::decode_label_ack(
        &send(
            labels::rename_label_request(
                &state,
                &labels::ContactLabel {
                    id: 1,
                    name: "Office".into(),
                },
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(list()[0].name, "Office");

    let head = engine.snapshot().unwrap()["accounts"][0]["head"]
        .as_u64()
        .unwrap();
    let assign = |ids: Vec<u32>| {
        labels::modify_contact_labels_request(
            &state,
            &[labels::ContactLabelAssignment {
                username: "sim_mei".into(),
                label_ids: ids,
            }],
        )
        .unwrap()
    };
    labels::decode_label_ack(&send(assign(vec![2, 1])).unwrap()).unwrap();
    assert!(send(assign(vec![9])).is_err());
    let field_61 =
        || labels::contact_label_list(&refreshed_contact(&engine, &session, "sim_mei")).unwrap();
    assert_eq!(field_61().as_deref(), Some("2,1"));
    // Deleting a label the contact has sends the contact again without it.
    labels::decode_label_ack(&send(labels::delete_labels_request(&state, &[2]).unwrap()).unwrap())
        .unwrap();
    assert_eq!(field_61().as_deref(), Some("1"));
    assert_eq!(list().len(), 1);
    let synced = engine
        .request(Request::Sync {
            session: session.clone(),
            cursor: encode_cursor(head).unwrap(),
        })
        .unwrap();
    assert_eq!(synced["commands"].as_array().unwrap().len(), 2);
}

#[test]
fn group_remark_save_to_contacts_announcement_and_qr_code_round_trip() {
    let scratch = wechat_platform::private_tempdir("simulator-group-extras-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let state = authorization("personal", session.generation, device()).unwrap();
    let send_group = |rpc: wechat_protocol::GroupRpc| -> Vec<u8> {
        let raw = engine
            .request(Request::GroupMutation {
                session: session.clone(),
                request: rpc,
            })
            .unwrap();
        serde_json::from_value(raw).unwrap()
    };

    let create_rpcs = wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Create {
            members: vec!["sim_mei".into(), "sim_daniel".into()],
            name: Some("Weekend Trail Crew".into()),
        },
        false,
    )
    .unwrap();
    let create_reply = send_group(create_rpcs.into_iter().next().unwrap());
    let room = wechat_protocol::observed_created_group(&create_reply).unwrap();

    let remark_of = |raw: &[u8]| -> String {
        let fields = p::decode(raw).unwrap();
        let inner = p::decode(p::data(&fields, 10).unwrap()).unwrap();
        String::from_utf8(p::data(&inner, 1).unwrap().to_vec()).unwrap()
    };
    let flags_of = |raw: &[u8]| -> u64 { p::scalar(&p::decode(raw).unwrap(), 8).unwrap() };

    let before = refreshed_contact(&engine, &session, &room);
    assert_eq!(remark_of(&before.raw), "");
    assert_eq!(flags_of(&before.raw) & 1, 0);

    // Set private group remark.
    let remark_rpc = wechat_protocol::group_contact_request(
        &before,
        &wechat_protocol::GroupMutation::Remark {
            group_id: room.clone(),
            remark: "Bay Area Hikes".into(),
        },
    )
    .unwrap();
    let remark_reply = send_group(remark_rpc.clone());
    assert!(
        wechat_protocol::decode_group_mutation(&remark_rpc, &remark_reply, &[])
            .unwrap()
            .accepted
    );
    let after_remark = refreshed_contact(&engine, &session, &room);
    assert_eq!(remark_of(&after_remark.raw), "Bay Area Hikes");
    assert_eq!(flags_of(&after_remark.raw) & 1, 0);

    // Save to contacts preserves the remark and sets bit 0x1.
    let save_rpc = wechat_protocol::group_contact_request(
        &after_remark,
        &wechat_protocol::GroupMutation::SaveToContacts {
            group_id: room.clone(),
            saved: true,
        },
    )
    .unwrap();
    let save_reply = send_group(save_rpc.clone());
    assert!(
        wechat_protocol::decode_group_mutation(&save_rpc, &save_reply, &[])
            .unwrap()
            .accepted
    );
    let after_save = refreshed_contact(&engine, &session, &room);
    assert_eq!(remark_of(&after_save.raw), "Bay Area Hikes");
    assert_eq!(flags_of(&after_save.raw) & 1, 1);

    // Clear remark preserves saved-to-contacts bit.
    let clear_remark_rpc = wechat_protocol::group_contact_request(
        &after_save,
        &wechat_protocol::GroupMutation::Remark {
            group_id: room.clone(),
            remark: String::new(),
        },
    )
    .unwrap();
    send_group(clear_remark_rpc);
    let after_clear = refreshed_contact(&engine, &session, &room);
    assert_eq!(remark_of(&after_clear.raw), "");
    assert_eq!(flags_of(&after_clear.raw) & 1, 1);

    // Publish and read back an announcement, then clear it.
    let source = wechat_protocol::group_announcement_source_id(&room, &state.own_username, 123_456);
    let data = "0123456789abcdef0123456789abcdef";
    let announce_rpc = wechat_protocol::group_announcement_request(
        &state,
        &wechat_protocol::GroupMutation::SetAnnouncement {
            group_id: room.clone(),
            text: "Saturday loop starts at 8:00am.".into(),
        },
        1_700_000_500,
        &source,
        data,
    )
    .unwrap();
    let announce_reply = send_group(announce_rpc.clone());
    assert!(
        wechat_protocol::decode_group_mutation(&announce_rpc, &announce_reply, &[])
            .unwrap()
            .accepted
    );
    let detail_raw: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::GroupDetail {
                session: session.clone(),
                room: room.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    let detail = wechat_protocol::decode_group_detail(&detail_raw, &room).unwrap();
    assert_eq!(detail.announcement, "Saturday loop starts at 8:00am.");

    // Group QR code returns a valid synthetic PNG for joined groups and rejects non-groups.
    let qr_raw: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::GroupQrCode {
                session: session.clone(),
                room: room.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    let qr = wechat_protocol::decode_group_qr_code(&qr_raw).unwrap();
    assert!(qr.image.starts_with(b"\x89PNG"));
    assert!(qr.url.is_none());
    assert!(engine
        .request(Request::GroupQrCode {
            session: session.clone(),
            room: "sim_mei".into(),
        })
        .is_err());
}

#[test]
fn folding_round_trips_for_direct_and_group_chats_and_clears_pin_and_unmute() {
    use wechat_protocol::{
        contact_folding_requests, contact_notification_request, contact_pinning_requests,
    };

    let scratch = wechat_platform::private_tempdir("simulator-folding-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");
    let other = login(&engine, "work");
    let state = authorization("personal", session.generation, device()).unwrap();
    let create = wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Create {
            members: vec!["sim_mei".into(), "sim_daniel".into()],
            name: Some("Fold group".into()),
        },
        false,
    )
    .unwrap();
    let room = mutate_group(&engine, &session, &create[0])
        .group_id
        .unwrap();

    // Direct chat: mute, pin, fold (unpins + sets secondary 0x80), then unmute (unfolds).
    let mei = refreshed_contact(&engine, &session, "sim_mei");
    let mute = contact_notification_request(&mei, true).unwrap();
    assert!(mutate_group(&engine, &session, &mute).accepted);
    let mei = refreshed_contact(&engine, &session, "sim_mei");
    for req in contact_pinning_requests(&mei, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let mei = refreshed_contact(&engine, &session, "sim_mei");
    for req in contact_folding_requests(&mei, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let mei_fields = p::decode(&refreshed_contact(&engine, &session, "sim_mei").raw).unwrap();
    assert_eq!(p::scalar(&mei_fields, 8).unwrap() & 0x800, 0);
    assert_eq!(p::scalar(&mei_fields, 83).unwrap(), 0x80);
    // Folding on one account does not affect another account.
    let other_mei = p::decode(&refreshed_contact(&engine, &other, "sim_mei").raw).unwrap();
    assert_eq!(p::scalar(&other_mei, 83).unwrap(), 0);
    // Unmuting a folded direct chat clears secondary 0x80 too.
    let mei = refreshed_contact(&engine, &session, "sim_mei");
    let unmute = contact_notification_request(&mei, false).unwrap();
    assert!(mutate_group(&engine, &session, &unmute).accepted);
    let mei_fields = p::decode(&refreshed_contact(&engine, &session, "sim_mei").raw).unwrap();
    assert_eq!(p::scalar(&mei_fields, 8).unwrap() & 0x200, 0);
    assert_eq!(p::scalar(&mei_fields, 83).unwrap(), 0);

    // Group: mute, pin, fold (opcode 74 + opcode 2 clears pin and sets 0x1000_0000).
    for req in wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Mute {
            thread_id: room.clone(),
            muted: true,
        },
        false,
    )
    .unwrap()
    {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let group = refreshed_contact(&engine, &session, &room);
    for req in contact_pinning_requests(&group, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let group = refreshed_contact(&engine, &session, &room);
    for req in contact_folding_requests(&group, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let group_fields = p::decode(&refreshed_contact(&engine, &session, &room).raw).unwrap();
    assert_eq!(p::scalar(&group_fields, 8).unwrap() & 0x800, 0);
    assert_ne!(p::scalar(&group_fields, 8).unwrap() & 0x1000_0000, 0);

    // Pinning a folded group unfolds it (opcode 74 + opcode 2).
    let group = refreshed_contact(&engine, &session, &room);
    for req in contact_pinning_requests(&group, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let group_fields = p::decode(&refreshed_contact(&engine, &session, &room).raw).unwrap();
    assert_ne!(p::scalar(&group_fields, 8).unwrap() & 0x800, 0);
    assert_eq!(p::scalar(&group_fields, 8).unwrap() & 0x1000_0000, 0);

    // Fold again, then unmute with minimized=true (opcode 20 + opcode 74 unfolds it).
    let group = refreshed_contact(&engine, &session, &room);
    for req in contact_folding_requests(&group, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    for req in wechat_protocol::group_mutation_requests(
        &state,
        &wechat_protocol::GroupMutation::Mute {
            thread_id: room.clone(),
            muted: false,
        },
        true,
    )
    .unwrap()
    {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let group_fields = p::decode(&refreshed_contact(&engine, &session, &room).raw).unwrap();
    assert_eq!(p::scalar(&group_fields, 17).unwrap(), 1);
    assert_eq!(p::scalar(&group_fields, 8).unwrap() & 0x1000_0000, 0);
}

#[test]
fn muting_and_pinning_a_starred_or_blocked_friend_preserves_mark_bits() {
    use wechat_protocol::{
        contact_mark_request, contact_notification_request, contact_pinning_requests, ContactMark,
    };

    let scratch = wechat_platform::private_tempdir("simulator-marks-mute-pin-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    // Star and block sim_mei via CGI 681 contact_mark_request.
    for mark in [ContactMark::Star, ContactMark::Block] {
        let current = refreshed_contact(&engine, &session, "sim_mei");
        let request = contact_mark_request(&current, mark, true).unwrap().unwrap();
        let raw: Vec<u8> = serde_json::from_value(
            engine
                .request(Request::ContactMutation {
                    session: session.clone(),
                    request,
                })
                .unwrap(),
        )
        .unwrap();
        assert_eq!(p::scalar(&p::decode(&raw).unwrap(), 1).unwrap(), 0);
    }
    let marked = refreshed_contact(&engine, &session, "sim_mei");
    let marked_flag = p::scalar(&p::decode(&marked.raw).unwrap(), 8).unwrap();
    assert_eq!(marked_flag & 0x48, 0x48, "star (0x40) and block (0x08) set");

    // Mute, pin, unmute, and unpin must all succeed and keep Star + Block intact.
    let mute = contact_notification_request(&marked, true).unwrap();
    assert!(mutate_group(&engine, &session, &mute).accepted);

    let after_mute = refreshed_contact(&engine, &session, "sim_mei");
    for req in contact_pinning_requests(&after_mute, true).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let after_pin = refreshed_contact(&engine, &session, "sim_mei");
    let flag_after_pin = p::scalar(&p::decode(&after_pin.raw).unwrap(), 8).unwrap();
    assert_eq!(
        flag_after_pin & (0x48 | 0x200 | 0x800),
        0x48 | 0x200 | 0x800
    );

    let unmute = contact_notification_request(&after_pin, false).unwrap();
    assert!(mutate_group(&engine, &session, &unmute).accepted);
    let after_unmute = refreshed_contact(&engine, &session, "sim_mei");
    for req in contact_pinning_requests(&after_unmute, false).unwrap() {
        assert!(mutate_group(&engine, &session, &req).accepted);
    }
    let final_rec = refreshed_contact(&engine, &session, "sim_mei");
    let final_flag = p::scalar(&p::decode(&final_rec.raw).unwrap(), 8).unwrap();
    assert_eq!(final_flag & 0x48, 0x48, "star and block bits preserved");
    assert_eq!(final_flag & (0x200 | 0x800), 0, "mute and pin bits cleared");
}
