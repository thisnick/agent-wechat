use super::*;
use wechat_protocol::{
    contact_mark_request, contact_remark_request,
    openim::{
        self, decode_command, decode_contact_reply, decode_resource, decode_sync, oplog_request,
        resource_request, sync_request, OpenImCommand, OpenImOplog,
    },
    ContactMark,
};

fn state_for(session: &Session) -> AccountState {
    authorization(
        &session.account,
        session.generation,
        DeviceProfile {
            device_id: vec![b'A'; 16],
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
    )
    .unwrap()
}

fn contact_rpc(
    engine: &Engine,
    session: &Session,
    request: &wechat_protocol::ContactRpc,
) -> Vec<u8> {
    serde_json::from_value(
        engine
            .request(Request::ContactMutation {
                session: session.clone(),
                request: request.clone(),
            })
            .unwrap(),
    )
    .unwrap()
}

fn lookup_ordinary(
    engine: &Engine,
    session: &Session,
    username: &str,
) -> wechat_protocol::ContactRecord {
    let ids = vec![username.to_owned()];
    let raw: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::Contacts {
                session: session.clone(),
                ids: ids.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    wechat_protocol::wire::decode_contacts(&raw, &ids)
        .unwrap()
        .contacts
        .remove(0)
}

#[test]
fn initial_sync_carries_profile_fields_for_seeded_friends() {
    let scratch = wechat_platform::private_tempdir("simulator-profile-fields-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = tests::login(&engine, "personal");
    let batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session,
                cursor: vec![],
            })
            .unwrap(),
    )
    .unwrap();
    let mei = batch
        .commands
        .iter()
        .filter(|c| c.id == 2)
        .map(|c| wechat_protocol::wire::decode_contact_record(&c.payload).unwrap())
        .find(|c| c.username == "sim_mei")
        .expect("seeded sim_mei contact");
    let fields = p::decode(&mei.raw).unwrap();
    assert_eq!(p::scalar(&fields, 5).unwrap(), 2);
    assert_eq!(p::data(&fields, 21).unwrap(), b"Coffee first.");
    assert_eq!(p::data(&fields, 38).unwrap(), b"US");
    assert_eq!(p::data(&fields, 19).unwrap(), b"California");
    assert_eq!(p::data(&fields, 20).unwrap(), b"San Francisco");
    assert_eq!(p::scalar(&fields, 27).unwrap(), 3);
    assert_eq!(p::scalar(&fields, 87).unwrap(), 1_700_000_000);
}

#[test]
fn cgi_681_star_and_block_preserve_remark_and_toggle_cleanly() {
    let scratch = wechat_platform::private_tempdir("simulator-contact-marks-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = tests::login(&engine, "personal");

    // Set remark first, then star and block, then change remark again.
    let current = lookup_ordinary(&engine, &session, "sim_mei");
    let remark_rpc = contact_remark_request(&current, "Mei (Work)").unwrap();
    contact_rpc(&engine, &session, &remark_rpc);

    let after_remark = lookup_ordinary(&engine, &session, "sim_mei");
    assert_eq!(after_remark.remark.as_deref(), Some("Mei (Work)"));

    let star_rpc = contact_mark_request(&after_remark, ContactMark::Star, true)
        .unwrap()
        .unwrap();
    contact_rpc(&engine, &session, &star_rpc);
    let after_star = lookup_ordinary(&engine, &session, "sim_mei");
    assert_eq!(after_star.remark.as_deref(), Some("Mei (Work)"));
    assert_ne!(
        p::scalar(&p::decode(&after_star.raw).unwrap(), 8).unwrap() & 0x40,
        0
    );

    let block_rpc = contact_mark_request(&after_star, ContactMark::Block, true)
        .unwrap()
        .unwrap();
    contact_rpc(&engine, &session, &block_rpc);
    let after_block = lookup_ordinary(&engine, &session, "sim_mei");
    let flag = p::scalar(&p::decode(&after_block.raw).unwrap(), 8).unwrap();
    assert_eq!(flag & 0x48, 0x48);

    // Updating remark keeps both Star and Block bits intact.
    let remark2 = contact_remark_request(&after_block, "Mei C.").unwrap();
    contact_rpc(&engine, &session, &remark2);
    let final_rec = lookup_ordinary(&engine, &session, "sim_mei");
    assert_eq!(final_rec.remark.as_deref(), Some("Mei C."));
    assert_eq!(
        p::scalar(&p::decode(&final_rec.raw).unwrap(), 8).unwrap() & 0x48,
        0x48
    );
}

#[test]
fn wecom_seed_sync_resource_lookup_and_oplog_flow() {
    let scratch = wechat_platform::private_tempdir("simulator-wecom-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = tests::login(&engine, "personal");
    let state = state_for(&session);

    // Drain initial regular notification before seeding WeCom.
    let first_poll: PollReply = serde_json::from_value(
        engine
            .request(Request::Poll {
                session: session.clone(),
                after: 0,
            })
            .unwrap(),
    )
    .unwrap();
    assert!(first_poll.notified && !first_poll.openim);

    let seeded = engine
        .control(Control::SeedWecom {
            account: "personal".into(),
        })
        .unwrap();
    assert_eq!(seeded["contact"], contacts::openim::WECOM_PEER);

    // OpenIM notice arrives on its own poll turn with notified=false.
    let poll: PollReply = serde_json::from_value(
        engine
            .request(Request::Poll {
                session: session.clone(),
                after: first_poll.sequence,
            })
            .unwrap(),
    )
    .unwrap();
    assert!(!poll.notified && !poll.moments && poll.openim);

    // CGI 810 delivers command 400 and merges OpenIM cursor into shared SyncKey.
    let base_batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session: session.clone(),
                cursor: vec![],
            })
            .unwrap(),
    )
    .unwrap();
    let sync_rpc = sync_request(&state, &base_batch.cursor).unwrap();
    let raw_sync = contact_rpc(&engine, &session, &sync_rpc);
    let reply = decode_sync(&raw_sync).unwrap();
    assert_eq!(reply.commands.len(), 1);
    let OpenImCommand::ModContact(record) = decode_command(&reply.commands[0]).unwrap().unwrap()
    else {
        panic!("expected command 400");
    };
    assert_eq!(record.username, contacts::openim::WECOM_PEER);
    assert_eq!(record.nickname, "Lin Wu");
    assert_eq!(record.app_id, "sim_openim_acme");
    assert_eq!(record.desc_wording_id, "sim_wording_acme");
    assert!(record.custom_info.is_some());
    let merged_cursor =
        wechat_protocol::wire::apply_cursor(&base_batch.cursor, &reply.sync_key, 0).unwrap();

    // Regular Sync accepts the merged cursor containing the OpenIM stream key.
    let next_batch: SyncBatch = serde_json::from_value(
        engine
            .request(Request::Sync {
                session: session.clone(),
                cursor: merged_cursor.clone(),
            })
            .unwrap(),
    )
    .unwrap();
    assert!(next_batch.commands.is_empty());

    // CGI 453 resolves the synthetic company wording.
    let res_rpc = resource_request("zh_CN", &record.app_id, &[&record.desc_wording_id]).unwrap();
    let res = decode_resource(&contact_rpc(&engine, &session, &res_rpc)).unwrap();
    assert_eq!(res.wordings.len(), 1);
    assert_eq!(res.wordings[0].text, "Acme Corp");

    // CGI 806 updates remark, star, and block and enqueues updated command 400.
    for change in [
        OpenImOplog::SetRemark {
            username: contacts::openim::WECOM_PEER.into(),
            remark: "Lin (Acme)".into(),
        },
        OpenImOplog::SetStar {
            username: contacts::openim::WECOM_PEER.into(),
            on: true,
        },
        OpenImOplog::SetBlackList {
            username: contacts::openim::WECOM_PEER.into(),
            on: true,
        },
    ] {
        contact_rpc(&engine, &session, &oplog_request(&change).unwrap());
    }
    let raw_lookup: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::OpenImContact {
                session: session.clone(),
                username: contacts::openim::WECOM_PEER.into(),
            })
            .unwrap(),
    )
    .unwrap();
    let looked_up = decode_contact_reply(&raw_lookup, contacts::openim::WECOM_PEER).unwrap();
    assert_eq!(looked_up.remark, "Lin (Acme)");
    assert_eq!(looked_up.flag & 0x48, 0x48);

    // CGI 806 DelContact enqueues command 402 and hides the contact from CGI 881.
    let del_rpc = oplog_request(&OpenImOplog::DelContact {
        username: contacts::openim::WECOM_PEER.into(),
    })
    .unwrap();
    contact_rpc(&engine, &session, &del_rpc);
    let sync2 = decode_sync(&contact_rpc(
        &engine,
        &session,
        &sync_request(&state, &merged_cursor).unwrap(),
    ))
    .unwrap();
    assert!(matches!(
        decode_command(sync2.commands.last().unwrap()).unwrap(),
        Some(OpenImCommand::DelContact(u)) if u == contacts::openim::WECOM_PEER
    ));
    let missing: Vec<u8> = serde_json::from_value(
        engine
            .request(Request::OpenImContact {
                session,
                username: contacts::openim::WECOM_PEER.into(),
            })
            .unwrap(),
    )
    .unwrap();
    assert!(openim::decode_contact_reply(&missing, contacts::openim::WECOM_PEER).is_err());
}
