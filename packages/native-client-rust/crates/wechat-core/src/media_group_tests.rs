//! Separately sent photos and videos that share one `<groupinfo>` are shown as
//! one collage by the official client. These tests store such groups through
//! sync and through an own send, and read them back through the message API.
use super::encrypted_roundtrip::{add, state};
use crate::{CatalogQuery, Core};
use serde_json::Value;
use std::sync::Arc;
use wechat_store::Store;

const GROUP: &str = "0b7f3c1e-5d2a-4c8e-9f61-2a4b6c8d0e1f";

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    // Marking a thread read also notifies the phone, which fails here.
    let upstream = Arc::new(crate::test_network_guard::Offline);
    let core = Core::with_upstream(store, None, upstream).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    (temporary, core)
}

fn grouped_image(index: usize, count: usize) -> String {
    format!(
        "<msg><img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" cdnmidimgurl=\"mid-{index}\" \
         length=\"123\" md5=\"00000000000000000000000000000000\" hdlength=\"0\"/>\
         <extcommoninfo><groupinfo><type>1</type><id>{GROUP}</id><count>{count}</count>\
         </groupinfo></extcommoninfo></msg>"
    )
}

/// Apply received messages from `peer`: a grouped photo for each `Some`
/// index, a text for `None`. Each is `(server ID, time, photo index)`.
fn receive(core: &Core, messages: &[(u64, u32, Option<usize>)], count: usize) {
    for (sid, time, photo) in messages {
        let body = photo.map_or_else(|| format!("text {sid}"), |i| grouped_image(i, count));
        let kind = if photo.is_some() { 3 } else { 1 };
        let command = add(kind, "peer", "synthetic_self", body.as_bytes(), *sid, *time);
        core.apply_sync_command("one", &command, &format!("receive-{sid}"), "live")
            .unwrap();
    }
}

fn page(core: &Core, limit: usize, cursor: Option<String>) -> Value {
    core.catalog_page(
        "one",
        "messages",
        Some("peer"),
        &CatalogQuery {
            limit: Some(limit),
            cursor,
            ..Default::default()
        },
    )
    .unwrap()
}

fn server_ids(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["serverId"].as_str().unwrap().to_owned())
        .collect()
}

fn next(page: &Value) -> Option<String> {
    page["nextCursor"].as_str().map(str::to_owned)
}

/// Each stored row's server ID and the last six bytes of its
/// `packed_info_data`, where a group member's field 13 is.
fn member_fields(core: &Core) -> Vec<(String, Vec<u8>)> {
    use base64::Engine as _;
    let page = core
        .profile_reader("one")
        .unwrap()
        .messages(&wechat_profile::MessageQuery {
            chat: Some("peer".into()),
            limit: Some(50),
            ..Default::default()
        })
        .unwrap();
    page.items
        .iter()
        .map(|message| {
            let Some(wechat_profile::SqlValue::Blob(packed)) =
                message.raw_fields.get("packed_info_data")
            else {
                panic!("no packed_info_data");
            };
            let packed = base64::engine::general_purpose::STANDARD
                .decode(packed)
                .unwrap();
            let sid = message.server_message_id.clone().unwrap();
            (sid, packed[packed.len().saturating_sub(6)..].to_vec())
        })
        .collect()
}

/// `packed_info_data` field 13 of a member the official client has not opened
/// yet, and of one it has opened or sent itself.
const UNOPENED: [u8; 6] = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x01];
const OPENED: [u8; 6] = [0x6a, 0x04, 0x08, 0x01, 0x10, 0x00];

/// Three photos of one group arrive one second apart, with a text in between.
/// The official client gives every member the first member's time and
/// consecutive sort sequences, so the group stays together, and a page that
/// ends inside the group is extended to its last member.
#[test]
fn received_group_stays_together_on_one_page_with_group_metadata() {
    let (_temporary, core) = fixture();
    receive(
        &core,
        &[
            (201, 1_000, Some(1)),
            (202, 1_001, None),
            (203, 1_002, Some(2)),
            (204, 1_003, Some(3)),
        ],
        3,
    );
    let first = page(&core, 2, None);
    let items = first["items"].as_array().unwrap();
    assert_eq!(server_ids(&first), ["202", "204", "203", "201"]);
    for item in &items[1..] {
        assert_eq!(item["mediaGroup"]["id"], GROUP);
        assert_eq!(item["mediaGroup"]["count"], 3);
        assert_eq!(item["mediaGroup"]["type"], 1);
        assert_eq!(item["createdAt"], items[3]["createdAt"]);
    }
    assert!(items[0].get("mediaGroup").is_none());
    assert!(first["nextCursor"].is_null());
    // Received members are stored "not opened yet", as the official client
    // stores them until someone opens the group.
    for (sid, field) in member_fields(&core) {
        if sid != "202" {
            assert_eq!(field, UNOPENED, "{sid}");
        }
    }
}

/// A member the account itself sent from another device arrives by sync and
/// is stored opened, like the official client's own sends.
#[test]
fn an_own_member_from_another_device_is_stored_opened() {
    let (_temporary, core) = fixture();
    for (sid, index) in [(701, 1), (702, 2)] {
        let body = grouped_image(index, 2);
        let command = add(3, "synthetic_self", "peer", body.as_bytes(), sid, 1_000);
        core.apply_sync_command("one", &command, &format!("own-{sid}"), "live")
            .unwrap();
    }
    let listed = page(&core, 50, None);
    assert_eq!(listed["items"][0]["direction"], "outgoing");
    assert_eq!(listed["items"][1]["mediaGroup"]["id"], GROUP);
    for (sid, field) in member_fields(&core) {
        assert_eq!(field, OPENED, "{sid}");
    }
}

#[test]
fn a_continued_page_runs_on_to_the_end_of_a_group() {
    let (_temporary, core) = fixture();
    receive(
        &core,
        &[
            (300, 990, None),
            (301, 1_000, Some(1)),
            (302, 1_001, Some(2)),
            (303, 1_002, Some(3)),
            (304, 1_003, None),
            (305, 1_004, None),
        ],
        3,
    );
    let first = page(&core, 2, None);
    assert_eq!(server_ids(&first), ["305", "304"]);
    let second = page(&core, 2, next(&first));
    assert_eq!(server_ids(&second), ["303", "302", "301"]);
    let third = page(&core, 2, next(&second));
    assert_eq!(server_ids(&third), ["300"]);
    assert!(third["nextCursor"].is_null());
}

/// The official client gives a message that arrives in a second a group
/// started in the next second, so it can't land between the members.
#[test]
fn a_message_in_a_groups_second_follows_the_group() {
    let (_temporary, core) = fixture();
    receive(
        &core,
        &[
            (401, 1_000, Some(1)),
            (402, 1_000, None),
            (403, 1_001, Some(2)),
        ],
        2,
    );
    assert_eq!(server_ids(&page(&core, 50, None)), ["402", "403", "401"]);
}

#[test]
fn a_recalled_member_keeps_its_group() {
    let (_temporary, core) = fixture();
    receive(&core, &[(501, 1_000, Some(1)), (502, 1_001, Some(2))], 2);
    let recall = add(
        10002,
        "peer",
        "synthetic_self",
        b"<sysmsg type='revokemsg'><revokemsg><session>peer</session><newmsgid>502</newmsgid>\
          <replacemsg><![CDATA[Recalled]]></replacemsg><revoketime>0</revoketime></revokemsg>\
          </sysmsg>",
        999,
        1_010,
    );
    core.apply_sync_command("one", &recall, "recall-502", "live")
        .unwrap();
    let items = page(&core, 50, None)["items"].clone();
    assert_eq!(items[0]["serverId"], "502");
    assert_eq!(items[0]["body"], "[Message recalled]");
    assert_eq!(items[0]["mediaGroup"]["id"], GROUP);
    assert_eq!(items[1]["mediaGroup"]["id"], GROUP);
}

/// An accepted own send that names a group is stored like a received member,
/// and storing it again changes nothing.
#[test]
fn an_own_group_send_is_stored_as_a_member() {
    let (_temporary, core) = fixture();
    let send = |index: usize, sid: u64| {
        core.project_accepted_media_source(
            "one",
            "peer",
            3,
            &grouped_image(index, 2),
            "[Photo]",
            2_000 + sid - 600,
            &sid.to_string(),
            &format!("send-{sid}"),
            None,
        )
        .unwrap()
    };
    let first = send(1, 601);
    send(2, 602);
    assert_eq!(send(1, 601), first);
    let listed = page(&core, 50, None);
    assert_eq!(server_ids(&listed), ["602", "601"]);
    let items = &listed["items"];
    assert_eq!(items[0]["direction"], "outgoing");
    assert_eq!(items[0]["createdAt"], items[1]["createdAt"]);
    assert_eq!(items[0]["mediaGroup"]["count"], 2);
    assert_eq!(items[1]["mediaGroup"]["id"], GROUP);
    for (sid, field) in member_fields(&core) {
        assert_eq!(field, OPENED, "{sid}");
    }
}

/// A 200-item chat page (first page, continued page, and chat search) whose
/// 200th message lands inside a media group extends past 200 items without
/// tripping page-size guards in `messages_by_ids` or recall normalization.
#[test]
fn a_max_limit_chat_page_and_search_extend_past_200_items() {
    let (_temporary, core) = fixture();
    // 3 older photos (times 1000..1002) followed by 199 newer texts (times 1100..1298):
    // newest-first positions 0..198 are the 199 texts, 199..201 are the 3 photos.
    let mut batch: Vec<(u64, u32, Option<usize>)> = vec![
        (1, 1_000, Some(1)),
        (2, 1_001, Some(2)),
        (3, 1_002, Some(3)),
    ];
    for i in 0..199u64 {
        batch.push((10 + i, 1_100 + i as u32, None));
    }
    receive(&core, &batch, 3);
    // First page with limit = 200 must return all 202 messages in one page.
    let full = page(&core, 200, None);
    assert_eq!(full["items"].as_array().unwrap().len(), 202);
    assert!(full["nextCursor"].is_null());
    // Chat search scans 200-item pages internally via `reader.messages` + `normalize_recalled_page`;
    // here index 199 is photo 3, so the internal page extends to 202 items.
    let searched = core
        .catalog_page(
            "one",
            "messages",
            Some("peer"),
            &CatalogQuery {
                search: Some("text 208".into()),
                limit: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(server_ids(&searched), ["208"]);
    // Continued page with limit = 200 after a 1-item first page also extends past 200
    // when one more newer message shifts the group to positions 200..202.
    receive(&core, &[(500, 1_400, None)], 3);
    let head = page(&core, 1, None);
    assert_eq!(server_ids(&head), ["500"]);
    let continued = page(&core, 200, next(&head));
    assert_eq!(continued["items"].as_array().unwrap().len(), 202);
    assert!(continued["nextCursor"].is_null());
}

/// Incoming media groups in a `@chatroom` (with a `sender:\n` prefix) and
/// videos (`type = 43`) share one group time and expose `mediaGroup`.
#[test]
fn chatroom_and_video_media_group_members_stay_together() {
    let (_temporary, core) = fixture();
    let room = "12345@chatroom";
    let photo = format!("wxid_alice:\n{}", grouped_image(1, 2));
    let video = format!(
        "wxid_alice:\n<msg><videomsg aeskey=\"0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b\" \
         cdnvideourl=\"vid-1\" length=\"456\" playlength=\"3\" md5=\"11111111111111111111111111111111\"/>\
         <extcommoninfo><groupinfo><type>1</type><id>{GROUP}</id><count>2</count>\
         </groupinfo></extcommoninfo></msg>"
    );
    let c1 = add(3, room, "synthetic_self", photo.as_bytes(), 801, 2_000);
    let c2 = add(43, room, "synthetic_self", video.as_bytes(), 802, 2_002);
    core.apply_sync_command("one", &c1, "room-801", "live")
        .unwrap();
    core.apply_sync_command("one", &c2, "room-802", "live")
        .unwrap();
    let listed = core
        .catalog_page(
            "one",
            "messages",
            Some(room),
            &CatalogQuery {
                limit: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(server_ids(&listed), ["802", "801"]);
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items[0]["type"], 43);
    assert_eq!(items[1]["type"], 3);
    assert_eq!(items[0]["senderId"], "wxid_alice");
    assert_eq!(items[0]["createdAt"], items[1]["createdAt"]);
    assert_eq!(items[0]["mediaGroup"]["id"], GROUP);
    assert_eq!(items[1]["mediaGroup"]["id"], GROUP);
}

/// A malformed group-chat media message fails envelope validation before
/// writing a `MessageGroupTimeInfo` row.
#[test]
fn malformed_incoming_group_message_does_not_write_group_time() {
    let (_temporary, core) = fixture();
    let room = "12345@chatroom";
    // Missing `sender:\n` prefix on an incoming group-chat photo.
    let bad = grouped_image(1, 2);
    let command = add(3, room, "synthetic_self", bad.as_bytes(), 901, 3_000);
    assert!(core
        .apply_sync_command("one", &command, "bad-901", "live")
        .is_err());
    // A valid message in the same second must not be pushed to 3_001_000.
    let c2 = add(1, room, "synthetic_self", b"wxid_alice:\nhello", 902, 3_000);
    core.apply_sync_command("one", &c2, "ok-902", "live")
        .unwrap();
    let reader = core.profile_reader("one").unwrap();
    let msg = &reader
        .messages(&wechat_profile::MessageQuery {
            chat: Some(room.into()),
            limit: Some(5),
            ..Default::default()
        })
        .unwrap()
        .items[0];
    assert_eq!(
        msg.raw_fields.get("sort_seq"),
        Some(&wechat_profile::SqlValue::Integer("3000000".into()))
    );
}

/// Redelivering a later group member (whose wire `created_at` differs from the
/// group's canonical `create_time`) under a new sync batch receipt succeeds as
/// a benign duplicate without recording a `message_already_in_profile` skip.
/// A redelivery whose stored row differs (such as an own-sent row with local
/// XML) still falls through to `plan_message_sort` instead of failing sync.
#[test]
fn redelivered_later_group_member_under_new_receipt_is_a_benign_duplicate() {
    let (_temporary, core) = fixture();
    receive(&core, &[(601, 1_000, Some(1)), (602, 1_003, Some(2))], 2);
    // Redeliver member 2 with its original wire time (1003 != stored group time 1000)
    // under a brand-new sync batch receipt.
    let duplicate = add(
        3,
        "peer",
        "synthetic_self",
        grouped_image(2, 2).as_bytes(),
        602,
        1_003,
    );
    core.apply_sync_command("one", &duplicate, "projected:batch-2:0", "live")
        .unwrap();
    assert!(core
        .store
        .runtime_prefix("one", "skipped-control:", 100)
        .unwrap()
        .is_empty());
    assert_eq!(server_ids(&page(&core, 10, None)), ["602", "601"]);
    // An own-sent row projected with local XML whose server echo arrives with
    // different XML and a different time falls back to `message_already_in_profile`
    // rather than stalling sync on a content conflict.
    core.project_accepted_media_source(
        "one",
        "peer",
        3,
        &grouped_image(1, 2),
        "[Photo]",
        2_000,
        "701",
        "send-701",
        None,
    )
    .unwrap();
    let echo_xml = format!("<?xml version=\"1.0\"?>{}", grouped_image(1, 2));
    let echo = add(3, "synthetic_self", "peer", echo_xml.as_bytes(), 701, 2_002);
    core.apply_sync_command("one", &echo, "projected:batch-2:1", "live")
        .unwrap();
    assert!(core
        .store
        .runtime("one", "skipped-control:projected:batch-2:1")
        .unwrap()
        .is_some());
}

fn thread_row(core: &Core, peer: &str) -> Value {
    core.catalog_page("one", "threads", None, &CatalogQuery::default())
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == peer)
        .cloned()
        .unwrap()
}

fn mark_peer_read(core: &Arc<Core>, peer: &str) -> Value {
    let version = thread_row(core, peer)["readStateVersion"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(core.mark_thread_read("one", peer, &version))
        .unwrap()
}

/// A later group member arriving with a newer wire timestamp after the thread
/// was marked read still counts as unread (even though its stored `create_time`
/// is the first member's older time), and a subsequent mark-read clears it.
#[test]
fn later_group_member_after_mark_read_counts_unread_and_clears() {
    let (_temporary, core) = fixture();
    receive(&core, &[(801, 1_000, Some(1))], 3);
    assert_eq!(thread_row(&core, "peer")["unreadCount"], 1);
    let first_read = mark_peer_read(&core, "peer");
    assert_eq!(first_read["projection"]["unreadCountAfter"], 0);
    assert_eq!(first_read["projection"]["lastClearUnreadTimestamp"], 1_000);
    // Member 2 arrives 3 s later; stored create_time is 1000, wire time is 1003.
    receive(&core, &[(802, 1_003, Some(2))], 3);
    assert_eq!(thread_row(&core, "peer")["unreadCount"], 1);
    let second_read = mark_peer_read(&core, "peer");
    assert_eq!(second_read["projection"]["unreadCountAfter"], 0);
    assert_eq!(second_read["projection"]["removedUnreadRows"], 1);
    assert_eq!(
        second_read["phoneNotification"]["lastMessageServerId"],
        "802"
    );
    assert_eq!(
        second_read["phoneNotification"]["lastMessageCreateTime"],
        1_000
    );
    assert_eq!(thread_row(&core, "peer")["unreadCount"], 0);
}

/// When `first_member_second` places a group (create_time T) after a newer text
/// (create_time T+1), `mark_thread_read` covers T+1 with the T+1 row's own
/// server ID and timestamp so the text does not stay unread and the read
/// notification stays self-consistent; and if the T+1 text was already marked
/// read before the group arrived, the group still counts unread.
#[test]
fn sort_fixed_group_after_newer_text_tracks_read_and_unread_cleanly() {
    // Case A: both text (1001) and sort-fixed group (1000 -> sort_seq 1_002_000)
    // are unread, then mark_thread_read clears both and reports (901, 1001).
    let (_temporary, core) = fixture();
    receive(&core, &[(901, 1_001, None), (902, 1_000, Some(1))], 2);
    assert_eq!(server_ids(&page(&core, 10, None)), ["902", "901"]);
    assert_eq!(thread_row(&core, "peer")["unreadCount"], 2);
    let read = mark_peer_read(&core, "peer");
    assert_eq!(read["projection"]["removedUnreadRows"], 2);
    assert_eq!(read["projection"]["unreadCountAfter"], 0);
    assert_eq!(read["projection"]["lastClearUnreadTimestamp"], 1_001);
    assert_eq!(read["phoneNotification"]["lastMessageServerId"], "901");
    assert_eq!(read["phoneNotification"]["lastMessageCreateTime"], 1_001);
    assert_eq!(thread_row(&core, "peer")["unreadCount"], 0);

    // Case B: text (1001) is already marked read before the sort-fixed group
    // (wire 1000 -> sort_seq 1_002_000) arrives; the group still counts unread
    // and clears on the next mark_thread_read.
    let (_temporary2, core2) = fixture();
    receive(&core2, &[(911, 1_001, None)], 2);
    assert_eq!(thread_row(&core2, "peer")["unreadCount"], 1);
    let first = mark_peer_read(&core2, "peer");
    assert_eq!(first["projection"]["unreadCountAfter"], 0);
    receive(&core2, &[(912, 1_000, Some(1))], 2);
    assert_eq!(thread_row(&core2, "peer")["unreadCount"], 1);
    let second = mark_peer_read(&core2, "peer");
    assert_eq!(second["projection"]["removedUnreadRows"], 1);
    assert_eq!(second["projection"]["unreadCountAfter"], 0);
    assert_eq!(thread_row(&core2, "peer")["unreadCount"], 0);
}

#[path = "media_reply_tests.rs"]
mod media_reply_tests;
