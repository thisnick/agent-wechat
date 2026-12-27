//! Synthetic payment messages and controls.
use super::encrypted_roundtrip::{add, state};
use super::*;
use crate::payments::{notice_row, parse_control, stored_notice};
use wechat_profile::TransferRecord;

const ME: &str = "synthetic_self";
const LATER: i64 = 4_102_444_800;

fn fixture() -> (tempfile::TempDir, Arc<Store>, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let state = state();
    core.test_managed_profile("one", &state).unwrap();
    (temporary, store, core)
}
fn transfer(
    from: &str,
    to: &str,
    status: i64,
    invalid: i64,
    server: u64,
    time: u32,
) -> SyncCommand {
    add(
        49,
        from,
        to,
        format!("<msg><appmsg><type>2000</type><title>Transfer</title><wcpayinfo><paysubtype>{status}</paysubtype><feedesc>￥0.01</feedesc><transcationid>tx1</transcationid><transferid>tr1</transferid><begintransfertime>100</begintransfertime><invalidtime>{invalid}</invalidtime></wcpayinfo></appmsg></msg>").as_bytes(),
        server,
        time,
    )
}
fn red_packet(thread: &str, from: &str, to: &str, server: u64, send_id: &str) -> SyncCommand {
    let link = format!("wxpay://synthetic?msgtype=1&sendid={send_id}&sign=private");
    let xml = format!(
        "<msg><appmsg><type>2001</type><title>Red Packet</title><wcpayinfo>\
         <sceneid>1002</sceneid><receivertitle>Best wishes</receivertitle>\
         <sendertitle>Best wishes</sendertitle><nativeurl><![CDATA[{link}]]></nativeurl>\
         </wcpayinfo></appmsg></msg>"
    );
    let body = if thread.ends_with("@chatroom") && from != ME {
        format!("member:\n{xml}")
    } else {
        xml
    };
    add(49, from, to, body.as_bytes(), server, 100)
}
fn control(from: &str, to: &str, inner: &str, server: u64) -> SyncCommand {
    add(
        10002,
        from,
        to,
        format!("<sysmsg type=\"paymsg\"><paymsg>{inner}</paymsg></sysmsg>").as_bytes(),
        server,
        90_000,
    )
}
fn expired(kind: i64, extra: &str) -> String {
    format!("<PayMsgType>{kind}</PayMsgType><fromusername>peer</fromusername><tousername>{ME}</tousername><transferid>tr1</transferid><content><![CDATA[Not accepted in 24 hours. <_wc_custom_link_ href=\"weixin://synthetic\">Refunded</_wc_custom_link_>]]></content>{extra}")
}
/// The control with a later server sequence.
fn sequenced(mut command: SyncCommand, sequence: u64) -> SyncCommand {
    use wechat_protocol::protobuf as p;
    // Field 13 is the fixture's last field.
    let tail = p::uint(13, 9);
    let end = command.payload.len() - tail.len();
    assert_eq!(&command.payload[end..], tail.as_slice());
    command.payload.truncate(end);
    command.payload.extend(p::uint(13, sequence));
    command
}
fn apply(core: &Core, command: &SyncCommand, receipt: &str) {
    core.apply_sync_command("one", command, receipt, "live")
        .unwrap();
}
fn messages(core: &Core, thread: &str) -> Vec<Value> {
    core.messages("one", thread, Some(50), None).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}
fn by_server(core: &Core, thread: &str, server: u64) -> Value {
    messages(core, thread)
        .into_iter()
        .find(|m| m["serverId"].as_str() == Some(&server.to_string()))
        .unwrap()
}
fn updates(store: &Store) -> Vec<Value> {
    let mut found = Vec::new();
    let mut after = 0;
    loop {
        let page = store.events("one", after, 200).unwrap();
        let Some(last) = page.last() else {
            return found;
        };
        after = last.cursor.parse().unwrap();
        found.extend(
            page.iter()
                .filter(|e| e.kind == "message.updated")
                .map(|e| serde_json::to_value(&e.data).unwrap()),
        );
    }
}

#[test]
fn an_expired_transfer_shows_its_status_and_notice_to_payer_and_receiver() {
    for (from, to, kind, notice) in [
        // The payer sees type 25's notice; the receiver only sees the status.
        (ME, "peer", 25, true),
        ("peer", ME, 25, false),
        ("peer", ME, 45, true),
        (ME, "peer", 45, true),
    ] {
        let (_temporary, store, core) = fixture();
        apply(&core, &transfer(from, to, 1, LATER, 11, 100), "t");
        assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "pending");
        let command = control("peer", ME, &expired(kind, ""), 12);
        apply(&core, &command, "c");
        let shown = by_server(&core, "peer", 11);
        assert_eq!(shown["summary"]["status"], "expired");
        assert!(shown["body"].as_str().unwrap().contains("Expired"));
        let rows = messages(&core, "peer");
        assert_eq!(rows.len(), if notice { 2 } else { 1 });
        if notice {
            let row = by_server(&core, "peer", 12);
            assert_eq!(row["type"], 10000);
            assert_eq!(row["body"], "Not accepted in 24 hours. Refunded");
            assert!(row["senderId"].is_null());
        }
        let changed = updates(&store);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0]["messageId"], shown["id"]);
        assert_eq!(
            changed[0]["direction"],
            if from == ME { "outgoing" } else { "incoming" }
        );
        // A replay changes nothing and adds no second notice.
        store.clear_runtime("one", "c").unwrap();
        apply(&core, &command, "c");
        apply(&core, &command, "another-receipt");
        assert_eq!(messages(&core, "peer").len(), rows.len());
        assert!(store.runtime("one", "skipped-control:c").unwrap().is_none());
    }
}

#[test]
fn expiry_finds_a_transfer_received_after_its_deadline() {
    let (_temporary, _store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, 200, 11, 100), "t");
    assert!(core
        .profile_reader("one")
        .unwrap()
        .transfer_record("tr1")
        .unwrap()
        .is_none());
    apply(&core, &control("peer", ME, &expired(25, ""), 12), "c");
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "expired");
}

#[test]
fn an_unknown_transfer_adds_no_row() {
    let (_temporary, _store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    apply(
        &core,
        &control("peer", ME, &expired(25, "").replace("tr1", "tr2"), 12),
        "c",
    );
    assert_eq!(messages(&core, "peer").len(), 1);
    let reader = core.profile_reader("one").unwrap();
    assert!(reader.transfer_record("tr2").unwrap().is_none());
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "pending");
}

#[test]
fn a_receipt_settles_the_request_and_both_messages_share_its_status() {
    let (_temporary, store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    apply(&core, &transfer(ME, "peer", 3, LATER, 13, 120), "r");
    let record = core
        .profile_reader("one")
        .unwrap()
        .transfer_record("tr1")
        .unwrap()
        .unwrap();
    assert_eq!(
        (record.message_server_id, record.second_message_server_id),
        (11, 13)
    );
    assert_eq!(
        (record.payer.as_str(), record.receiver.as_str()),
        ("peer", ME)
    );
    for server in [11, 13] {
        assert_eq!(
            by_server(&core, "peer", server)["summary"]["status"],
            "accepted"
        );
    }
    // Only the request, whose shown status changed, is announced again.
    let changed = updates(&store);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["messageId"], by_server(&core, "peer", 11)["id"]);
    assert_eq!(changed[0]["change"], "payment_status_changed");
    // The receipt message is announced before the update of the request it
    // settles, and its command's receipt is written after both.
    let events = store.events("one", 0, 200).unwrap();
    let position = |kind: &str, id: &Value| {
        let found = events
            .iter()
            .position(|e| e.kind == kind && e.data["messageId"] == *id);
        found.unwrap()
    };
    let receipt_message = by_server(&core, "peer", 13)["id"].clone();
    let committed = position("message.committed", &receipt_message);
    assert!(committed < position("message.updated", &changed[0]["messageId"]));
    assert!(store.runtime("one", "r").unwrap().is_some());
}

#[test]
fn a_receipt_or_expiry_settles_a_request_saved_without_a_status() {
    let seed_other_side = |core: &Core| {
        let (location, keys) = core.profile_location_keys("one").unwrap();
        wechat_profile::apply_transfer_record(
            &location,
            &keys,
            &TransferRecord {
                transfer_id: "tr1".into(),
                transaction_id: String::new(),
                message_server_id: 0,
                second_message_server_id: 99,
                session: "peer".into(),
                status: 1,
                receiver: ME.into(),
                payer: "peer".into(),
                begin_time: 0,
                modified_time: 0,
                invalid_time: 0,
            },
            &core.write_options("one", "seed").unwrap(),
        )
        .unwrap();
    };
    // A request past its deadline isn't recorded until its receipt arrives.
    let (_temporary, store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, 200, 11, 100), "t");
    let receipt = transfer(ME, "peer", 3, 200, 13, 120);
    apply(&core, &receipt, "r");
    for server in [11, 13] {
        assert_eq!(
            by_server(&core, "peer", server)["summary"]["status"],
            "accepted"
        );
    }
    let request = by_server(&core, "peer", 11)["id"].clone();
    assert!(updates(&store).iter().any(|e| e["messageId"] == request));
    // A replay after a crash before the event announces the request again.
    store.clear_runtime("one", "r").unwrap();
    apply(&core, &receipt, "r");
    assert_eq!(updates(&store).len(), 1);
    // A row that only knows the other side is completed by an expiry.
    let (_temporary, _store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, 200, 11, 100), "t");
    seed_other_side(&core);
    apply(&core, &control("peer", ME, &expired(25, ""), 12), "c");
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "expired");
}

#[test]
fn an_unfamiliar_payment_database_never_holds_a_message() {
    let (_temporary, store, core) = fixture();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let db =
        rusqlite::Connection::open(location.root().join("db_storage/general/general.db")).unwrap();
    let password = state().database_password.clone();
    assert_eq!(
        unsafe {
            rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), password.len() as i32)
        },
        0
    );
    db.execute_batch("PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;ALTER TABLE transferTable ADD COLUMN unknown TEXT;").unwrap();
    drop(db);
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "pending");
    assert!(store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == "message.committed"));
    apply(&core, &control("peer", ME, &expired(25, ""), 12), "c");
    assert!(store.runtime("one", "skipped-control:c").unwrap().is_some());
}

#[test]
fn a_failed_notice_update_is_retried() {
    let (_temporary, store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    let notice = |sequence| sequenced(control("peer", ME, &expired(45, ""), 12), sequence);
    apply(&core, &notice(20), "n1");
    let (location, _) = core.profile_location_keys("one").unwrap();
    let session = location.root().join("db_storage/session/session.db");
    let aside = session.with_extension("aside");
    let second = sequenced(
        control(
            "peer",
            ME,
            &expired(45, "").replace("Not accepted", "Still not accepted"),
            12,
        ),
        21,
    );
    std::fs::rename(&session, &aside).unwrap();
    assert!(core
        .apply_sync_command("one", &second, "n2", "live")
        .is_err());
    assert!(store.runtime("one", "n2").unwrap().is_none());
    assert!(store
        .runtime("one", "skipped-control:n2")
        .unwrap()
        .is_none());
    std::fs::rename(&aside, &session).unwrap();
    apply(&core, &second, "n2");
    assert_eq!(
        by_server(&core, "peer", 12)["body"],
        "Still not accepted in 24 hours. Refunded"
    );
}

#[test]
fn a_refused_notice_keeps_its_bytes_and_still_expires_the_transfer() {
    let (_temporary, store, core) = fixture();
    apply(&core, &transfer(ME, "peer", 1, LATER, 11, 100), "t");
    let inner = expired(25, "").replace("Not accepted", "Not < accepted");
    apply(&core, &control("peer", ME, &inner, 12), "c");
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "expired");
    assert_eq!(messages(&core, "peer").len(), 1);
    assert!(store.runtime("one", "skipped-control:c").unwrap().is_some());
}

#[test]
fn an_expired_red_packet_shows_its_status() {
    // One account for every case: each case sends its own packet, with its own
    // send ID and server IDs, so no case can see another's packet or update.
    let (_temporary, store, core) = fixture();
    let mut case = 0u64;
    for (thread, from, to) in [
        ("peer", "peer", ME),
        ("peer", ME, "peer"),
        ("room@chatroom", "room@chatroom", ME),
        ("room@chatroom", ME, "room@chatroom"),
    ] {
        for (status, received, shown) in [
            (6, 0, "expired"),
            (5, 0, "expired"),
            (5, 2, "opened"),
            (3, 0, "unknown"),
        ] {
            case += 1;
            let (packet, notice) = (100 + 2 * case, 101 + 2 * case);
            let send_id = format!("send{case}");
            let listed = messages(&core, thread).len();
            let updated = updates(&store).len();
            apply(
                &core,
                &red_packet(thread, from, to, packet, &send_id),
                &format!("p{case}"),
            );
            let before = by_server(&core, thread, packet);
            assert_eq!(before["summary"]["status"], "unknown");
            let inner = format!(
                "<PayMsgType>70</PayMsgType><SendId>{send_id}</SendId><HbType>1</HbType>\
                 <HbStatus>{status}</HbStatus><ReceiveStatus>{received}</ReceiveStatus>"
            );
            apply(
                &core,
                &control("peer", ME, &inner, notice),
                &format!("c{case}"),
            );
            let after = by_server(&core, thread, packet);
            // A sender's first update keeps the sender's own receive status.
            let expected = if shown == "opened" && from == ME {
                "expired"
            } else {
                shown
            };
            assert_eq!(after["summary"]["status"], expected);
            assert!(!after.to_string().contains("private"));
            assert_eq!(messages(&core, thread).len(), listed + 1);
            let changed = updates(&store);
            assert_eq!(changed.len(), updated + 1);
            assert_eq!(changed[updated]["messageId"], after["id"]);
        }
    }
}

#[test]
fn other_payment_controls_stay_skipped_with_a_label() {
    let (_temporary, store, core) = fixture();
    for kind in [18, 22, 62, 99] {
        let receipt = format!("c{kind}");
        apply(
            &core,
            &control("peer", ME, &format!("<PayMsgType>{kind}</PayMsgType>"), 12),
            &receipt,
        );
        let label: Value = serde_json::from_slice(
            &store
                .runtime("one", &format!("skipped-control:{receipt}"))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(label["systemKind"], "paymsg");
    }
}

#[test]
fn malformed_controls_and_notices_are_refused() {
    let parse = |inner: &str| {
        let command = control("peer", ME, inner, 12);
        parse_control(&wechat_protocol::wire::decode_add_message(&command.payload, ME).unwrap())
    };
    assert!(parse(&expired(25, "")).is_some());
    assert!(parse(&expired(25, "<transferid>other</transferid>")).is_none());
    assert!(parse("<PayMsgType>25</PayMsgType>").is_none());
    assert!(parse("<PayMsgType>70</PayMsgType><HbStatus>x</HbStatus>").is_none());
    assert_eq!(notice_row(" "), None);
    assert_eq!(notice_row("a < b"), None);
    assert_eq!(notice_row("one ]]> two"), None);
    let row = notice_row("one <img src=\"a]]>\"/> two").unwrap_or_default();
    assert!(row.is_empty() || stored_notice(&row).is_some());
    assert_eq!(stored_notice("<sysmsg type=\"revokemsg\"/>"), None);
}

#[test]
fn the_receivers_reminders_and_expiry_share_one_notice_and_settle_the_status() {
    // The order, layout and shared message ID WeChat sends to a receiver.
    let reminder = |kind: &str, text: &str| {
        format!("\n        <PayMsgType>45</PayMsgType>\n        <fromusername>peer</fromusername>\n        <tousername>{ME}</tousername>\n        <content><![CDATA[{text}]]></content>\n        <transferid><![CDATA[tr1]]></transferid>\n        <transfer_msg_type>{kind}</transfer_msg_type>\n        \n    ")
    };
    let link = "<_wc_custom_link_ href=\"weixin://wxpay/transfer/synthetic?fromusername=peer&transferid=tr1\">transfer</_wc_custom_link_>";
    let (_temporary, store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    let notices = [
        ("r1", "1", format!("You have a {link} to accept"), 20),
        ("r2", "2", format!("Your {link} expires in 2 hours"), 21),
        ("r3", "", format!("Your {link} expired"), 22),
    ]
    .map(|(receipt, kind, text, sequence)| {
        (
            receipt,
            sequenced(control("peer", ME, &reminder(kind, &text), 12), sequence),
        )
    });
    let preview = || {
        let page = core
            .catalog_page("one", "threads", None, &Default::default())
            .unwrap();
        page["items"][0]["lastMessage"]["text"].clone()
    };
    for ((receipt, command), (status, body)) in notices.iter().zip([
        ("pending", "You have a transfer to accept"),
        ("pending", "Your transfer expires in 2 hours"),
        ("expired", "Your transfer expired"),
    ]) {
        apply(&core, command, receipt);
        assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], status);
        assert_eq!(by_server(&core, "peer", 12)["body"], body);
        assert_eq!(preview(), body);
        assert_eq!(messages(&core, "peer").len(), 2);
    }
    let notice = by_server(&core, "peer", 12);
    assert_eq!(
        updates(&store)
            .iter()
            .filter(|event| event["messageId"] == notice["id"])
            .count(),
        2
    );
    // A delayed or replayed earlier notice doesn't bring its text back.
    apply(&core, &notices[0].1, "again-1");
    apply(&core, &notices[1].1, "again-2");
    store.clear_runtime("one", "r1").unwrap();
    apply(&core, &notices[0].1, "r1");
    assert_eq!(
        by_server(&core, "peer", 12)["body"],
        "Your transfer expired"
    );
    let last = control("peer", ME, "<PayMsgType>25</PayMsgType><fromusername><![CDATA[peer]]></fromusername><paymsgid><![CDATA[tr1]]></paymsgid><transferid><![CDATA[tr1]]></transferid><transcationId><![CDATA[tx1]]></transcationId><content><![CDATA[]]></content>", 14);
    apply(&core, &last, "r4");
    assert_eq!(messages(&core, "peer").len(), 2);
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "expired");
}

#[test]
fn a_notice_never_replaces_another_kind_of_message() {
    let (_temporary, _store, core) = fixture();
    apply(&core, &transfer(ME, "peer", 1, LATER, 11, 100), "t");
    apply(
        &core,
        &add(10000, "peer", ME, b"Plain notice", 12, 100),
        "n",
    );
    apply(&core, &add(1, "peer", ME, b"Hello", 13, 101), "h");
    for (server, body) in [(12, "Plain notice"), (13, "Hello")] {
        let command = sequenced(control("peer", ME, &expired(45, ""), server), 50);
        apply(&core, &command, &format!("c{server}"));
        assert_eq!(by_server(&core, "peer", server)["body"], body);
    }
    assert_eq!(by_server(&core, "peer", 11)["summary"]["status"], "expired");
}

#[test]
fn transfer_notice_with_xml_1_0_controls_in_display_name_is_stored_and_preserved() {
    let (_temporary, _store, core) = fixture();
    apply(&core, &transfer("peer", ME, 1, LATER, 11, 100), "t");
    for (index, ch) in ['\u{007f}', '\u{0085}', '\u{009f}'].into_iter().enumerate() {
        let notice = format!("\"{ch}Ann\" received your transfer");
        let inner = format!(
            "<PayMsgType>45</PayMsgType><fromusername>peer</fromusername>\
             <tousername>{ME}</tousername><content><![CDATA[{notice}]]></content>\
             <transferid><![CDATA[tr1]]></transferid><transfer_msg_type>1</transfer_msg_type>"
        );
        let server = 30 + index as u64;
        let receipt = format!("pay-ctrl-{index}");
        let command = sequenced(control("peer", ME, &inner, server), 60 + index as u64);
        apply(&core, &command, &receipt);
        assert!(core
            .store
            .runtime("one", &format!("skipped-control:{receipt}"))
            .unwrap()
            .is_none());
        assert_eq!(by_server(&core, "peer", server)["body"], notice);
    }
    for bad in ['\u{0000}', '\u{0001}', '\u{000b}', '\u{001f}'] {
        assert_eq!(
            notice_row(&format!("\"{bad}Ann\" received your transfer")),
            None
        );
    }
    // The row is XML, which can't hold these two, so they are left out of it.
    let clean = notice_row("\"Ann\" received your transfer");
    assert!(clean.is_some());
    for left_out in ['\u{fffe}', '\u{ffff}'] {
        let notice = format!("\"{left_out}Ann\" received your transfer");
        assert_eq!(notice_row(&notice), clean);
    }
}
