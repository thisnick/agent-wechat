//! Expected bytes are hand-written from the Linux 4.1.13.26 message shapes in
//! the static report (`OpenIMSyncRequest/Response`, `ReliableSyncRequest/
//! Response`, `OpenIMChatRoomContact`), with made-up values. None of them come
//! from this crate's encoder.
use super::*;

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "synthetic_self".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: crate::AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn hex(value: &str) -> Vec<u8> {
    hex::decode(value).unwrap()
}

#[test]
fn the_810_request_sends_the_fixed_selector_and_the_shared_key() {
    let rpc = sync_request(&state(), &[]).unwrap();
    assert_eq!(
        (rpc.cgi, rpc.path.as_str()),
        (810, "/cgi-bin/micromsg-bin/openimsync")
    );
    // f1 BaseRequest, then f2 = 0x200000, then f3 = {1: 1, 2: [0x00]} for an
    // account without a SyncKey.
    assert_eq!(rpc.body[0], 0x0a);
    assert!(rpc
        .body
        .ends_with(&hex(concat!("1080808001", "1a050801120100"))));
    let key = hex("0801120408161007");
    let rpc = sync_request(&state(), &key).unwrap();
    assert!(rpc.body.ends_with(&hex(concat!(
        "1080808001",                   // f2
        "1a0c080812080801120408161007", // f3 {1: 8, 2: key}
    ))));
}

#[test]
fn the_810_reply_unwraps_commands_and_keeps_the_returned_key() {
    let raw = hex(concat!(
        "0a020800",                     // f1 BaseResponse {1: 0}
        "1217",                         // f2 CmdList
        "0802",                         //   count 2
        "120a08900312050801120178",     //   {400, buffer "x"}
        "120708910312020800",           //   {401, empty buffer}
        "1801",                         // f3 continue flag (ignored by Linux)
        "220c080812080801120408161007", // f4 KeyBuf {22: 7}
    ));
    let reply = decode_sync(&raw).unwrap();
    assert_eq!(reply.commands.len(), 2);
    assert_eq!(
        (reply.commands[0].id, reply.commands[0].payload.as_slice()),
        (400, &b"x"[..])
    );
    assert_eq!(
        (reply.commands[1].id, reply.commands[1].payload.len()),
        (401, 0)
    );
    assert_eq!(reply.continue_flag, 1);
    assert_eq!(reply.sync_key, hex("0801120408161007"));
    assert_eq!(wire::decode_cursor(&reply.sync_key).unwrap(), vec![(22, 7)]);
}

#[test]
fn an_810_reply_without_a_key_or_with_a_bad_count_or_code_is_handled() {
    let reply = decode_sync(&hex("0a020800")).unwrap();
    assert!(reply.commands.is_empty() && reply.sync_key.is_empty());
    // CmdList says 2 items but holds 1.
    let short = concat!("0a020800", "120e0802", "120a08900312050801120178");
    assert!(decode_sync(&hex(short)).is_err());
    let rejected = decode_sync(&hex("0a0b08ffffffffffffffffff01"))
        .err()
        .unwrap();
    let failure = ServiceRejected::find(&rejected).unwrap();
    assert_eq!((failure.service, failure.code), (Service::ContactSync, -1));
}

#[test]
fn the_15031_request_carries_scene_notify_buffer_and_key() {
    assert!(
        contact_sync_request(&state(), ContactSyncScene::Login, 0, &[], &[])
            .unwrap()
            .is_none()
    );
    let rpc = contact_sync_request(&state(), ContactSyncScene::Login, 0, b"b", b"k")
        .unwrap()
        .unwrap();
    assert_eq!(
        (rpc.cgi, rpc.path.as_str()),
        (15031, "/cgi-bin/micromsg-bin/openimcontactsync")
    );
    assert!(rpc
        .body
        .ends_with(&hex(concat!("1007", "1800", "220162", "2a016b"))));
    let rpc = contact_sync_request(&state(), ContactSyncScene::Notified, 300, &[], b"k")
        .unwrap()
        .unwrap();
    // scene 3, f3 = 300 (0xac 0x02), empty f4.
    assert!(rpc
        .body
        .ends_with(&hex(concat!("1003", "18ac02", "2200", "2a016b"))));
    assert_eq!(ContactSyncScene::AutoAuth.wire(), 1);
    assert_eq!(ContactSyncScene::Continuation.wire(), 4);
}

#[test]
fn the_15031_reply_reads_flags_buffer_and_raw_items() {
    let raw = hex(concat!(
        "0a020800",                           // f1 BaseResponse {1: 0}
        "10001001",                           // f2 continue flags 0, 1
        "1a026e62",                           // f3 new buffer "nb"
        "220f089203120a0a0861406f70656e696d", // f4 {402, raw {1: "a@openim"}}
        "4801",                               // unknown field 9
    ));
    let reply = decode_contact_sync(&raw).unwrap();
    assert!(!reply.reset && reply.has_more());
    assert_eq!(reply.continuation, vec![0, 1]);
    assert_eq!(reply.buffer, b"nb");
    assert_eq!(
        decode_command(&reply.commands[0]).unwrap(),
        Some(OpenImCommand::DelContact("a@openim".into()))
    );
    let last = decode_contact_sync(&hex(concat!("0a020800", "1000", "1a026e62"))).unwrap();
    assert!(!last.has_more());
}

#[test]
fn a_reset_keeps_the_new_buffer_and_other_codes_are_rejections() {
    // BaseResponse {1: -2006}, a new buffer, and an item Linux does not process.
    let raw = hex(concat!(
        "0a0b08aaf0ffffffffffffff01",
        "1a0172",
        "220708900312020a00", // an item Linux does not process
    ));
    let reply = decode_contact_sync(&raw).unwrap();
    assert!(reply.reset && !reply.has_more());
    assert_eq!(reply.buffer, b"r");
    assert!(reply.commands.is_empty());
    let rejected = decode_contact_sync(&hex("0a0b08d4ffffffffffffffff01"))
        .err()
        .unwrap();
    assert_eq!(ServiceRejected::find(&rejected).unwrap().code, -44);
}

#[test]
fn commands_decode_by_id_and_unknown_ids_are_skipped() {
    let command = |id, payload: &str| wire::SyncCommand {
        id,
        payload: hex(payload),
    };
    // 403: {1: "g@im.chatroom", 3: {1: "T"}, 8: 1, 9: 4, 10: "wx01"}.
    let group = command(
        403,
        concat!(
            "0a0d6740696d2e63686174726f6f6d", // 1: "g@im.chatroom"
            "1a032a0154",                     // 3: {5: "T"} (the group name)
            "4001",                           // 8: 1
            "4804",                           // 9: 4
            "520477783031",                   // 10: "wx01"
        ),
    );
    let Some(OpenImCommand::ModChatroom(room)) = decode_command(&group).unwrap() else {
        panic!("not a group");
    };
    assert_eq!(room.username, "g@im.chatroom");
    assert_eq!(room.nickname, "T");
    assert_eq!(
        (room.flag, room.ext_flag, room.app_id.as_str()),
        (1, 4, "wx01")
    );
    assert_eq!(room.local_type(), 1);
    assert_eq!(
        decode_command(&command(404, "0a0d6740696d2e63686174726f6f6d")).unwrap(),
        Some(OpenImCommand::Refresh("g@im.chatroom".into()))
    );
    let Some(OpenImCommand::ModContact(contact)) =
        decode_command(&command(400, "0a0a616263406f70656e696d1801")).unwrap()
    else {
        panic!("not a contact");
    };
    assert_eq!(contact.local_type(), 5);
    assert_eq!(decode_command(&command(401, "0800")).unwrap(), None);
    // A 400 whose field 3 is bytes, and a 402 for an ordinary ID.
    assert!(decode_command(&command(400, "0a0a616263406f70656e696d1a0131")).is_err());
    assert!(decode_command(&command(402, "0a0477786964")).is_err());
}
