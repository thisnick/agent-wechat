use super::*;

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
        own_username: "me".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

fn recall(ids: &[&str]) -> BatchMessageRecall {
    BatchMessageRecall {
        peer_username: "you".into(),
        server_ids: ids.iter().map(|id| (*id).into()).collect(),
        requested_at: 300,
    }
}

fn reply(service_code: i32) -> Option<MessageRecallReply> {
    Some(MessageRecallReply {
        service_code,
        accepted: service_code == 0,
    })
}

fn hex(text: &str) -> Vec<u8> {
    hex::decode(text.replace(' ', "")).unwrap()
}

#[test]
fn request_names_the_chat_once_and_each_message_by_its_full_server_id() {
    let body = request(&state(), &recall(&["300", "18446744073709551615"])).unwrap();
    let base = p::decode(&body).unwrap();
    let base = p::data(&base, 1).unwrap().len();
    // Written out by hand from the request the service accepted: own name, chat,
    // count, time, then one nested message per server ID.
    assert_eq!(
        body[2 + base..],
        hex("12026d65 1a03796f75 2002 28ac02 3203 08ac02 320b 08ffffffffffffffffff01")
    );
}

/// The reply layout the service returned for an accepted batch, with synthetic
/// server IDs: a base response, then per message a base response and its ID.
#[test]
fn each_message_gets_its_own_status_in_request_order() {
    let accepted = hex("0a06080012020a00 1a0b 0a06080012020a00 10ac02 1a0a 0a06080012020a00 1001");
    assert_eq!(
        response(&recall(&["1", "300"]), &accepted).unwrap(),
        [reply(0), reply(0)]
    );
    // The second message is refused with -13.
    let partial =
        hex("0a06080012020a00 1a0b 0a06080012020a00 10ac02 1a0f 0a0b08f3ffffffffffffffff01 1001");
    assert_eq!(
        response(&recall(&["300", "1"]), &partial).unwrap(),
        [reply(0), reply(-13)]
    );
}

#[test]
fn a_message_the_reply_does_not_settle_stays_unknown() {
    let base = "0a06080012020a00";
    for (items, why) in [
        ("", "missing item"),
        ("1a0a 0a06080012020a00 1002", "another message's item"),
        ("1a02 1001", "item without a status"),
        (
            "1a0a 0a06080012020a00 1001 1a0a 0a06080012020a00 1001",
            "repeated item",
        ),
    ] {
        let bytes = hex(&format!("{base}{items}"));
        assert_eq!(response(&recall(&["1"]), &bytes).unwrap(), [None], "{why}");
    }
    for (items, why) in [("1a02 0a00", "no ID"), ("1801", "not a message")] {
        let bytes = hex(&format!("{base}{items}"));
        assert!(response(&recall(&["1"]), &bytes).is_err(), "{why}");
    }
    assert!(response(&recall(&["1"]), &[]).is_err());
}

#[test]
fn a_refused_request_refuses_messages_it_does_not_contradict() {
    // Base status -2 and one item that claims success for message 1.
    let bytes = hex("0a0b08feffffffffffffffff01 1a0a 0a06080012020a00 1001");
    assert_eq!(
        response(&recall(&["1", "2"]), &bytes).unwrap(),
        [None, reply(-2)]
    );
}

#[test]
fn invalid_or_repeated_targets_are_rejected_before_transport() {
    let many: Vec<String> = (1..=BATCH_RECALL_MAX + 1).map(|n| n.to_string()).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for ids in [&[][..], &["0"], &["01"], &["x"], &["7", "7"], &many] {
        assert!(request(&state(), &recall(ids)).is_err());
    }
    assert!(request(&state(), &recall(&many[1..])).is_ok());
    let mut no_chat = recall(&["1"]);
    no_chat.peer_username.clear();
    assert!(request(&state(), &no_chat).is_err());
    let mut no_time = recall(&["1"]);
    no_time.requested_at = 0;
    assert!(request(&state(), &no_time).is_err());
}
