//! Pinning group messages against a scripted server: what is sent, when
//! nothing is sent, and how a refusal and a lost reply are reported. All data
//! is synthetic.
use super::super::tests::fixture;
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::add;
use std::sync::Mutex;
use wechat_profile::{ContactProjection, SqlValue};

const ROOM: &str = "synthetic@chatroom";
const OWN: &str = "synthetic_self";

/// How the server answers the next change; otherwise it applies it.
enum Answer {
    Refused,
    /// Applied, but every later read of the list is refused.
    ListRefused,
    /// The reply is lost, after the change was applied or before.
    Lost {
        applied: bool,
    },
    NotSubmitted,
}

#[derive(Default)]
struct Server {
    /// The base code of every list reply.
    list_code: Mutex<i32>,
    /// Bytes to send in place of the pin list.
    list_bytes: Mutex<Option<Vec<u8>>>,
    pins: Mutex<Vec<(u32, GroupPinChange)>>,
    sent: Mutex<Vec<GroupPinChange>>,
    next: Mutex<Option<Answer>>,
}

impl Server {
    fn answer_next(&self, answer: Answer) {
        *self.next.lock().unwrap() = Some(answer);
    }
    fn sent(&self) -> Vec<GroupPinChange> {
        self.sent.lock().unwrap().clone()
    }
    fn apply(&self, change: &GroupPinChange) {
        let mut pins = self.pins.lock().unwrap();
        match change {
            GroupPinChange::Pin { .. } => {
                // The next number, or 4 for the first pin. A sixth pin
                // replaces the earliest.
                let id = pins.iter().map(|(id, _)| id + 1).max().unwrap_or(4);
                pins.push((id, change.clone()));
                if pins.len() > MAX_PINS {
                    pins.remove(0);
                }
            }
            _ => pins.retain(|(_, pin)| pin.server_id() != change.server_id()),
        }
    }
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn group_detail_raw(&self, _: &mut AccountState, room: &str) -> Result<Vec<u8>> {
        assert_eq!(room, ROOM);
        let items: Vec<_> = self
            .pins
            .lock()
            .unwrap()
            .iter()
            .map(|(id, pin)| {
                let GroupPinChange::Pin {
                    server_id,
                    message_type,
                    summary,
                    sender,
                } = pin
                else {
                    unreachable!("only pins are kept")
                };
                let item = [
                    p::uint(1, (*id).into()),
                    p::bytes(2, b"peer"),
                    p::uint(3, *server_id),
                    p::uint(4, (*message_type).into()),
                    p::bytes(5, summary.as_bytes()),
                    p::bytes(6, sender.as_bytes()),
                ];
                p::bytes(1, &item.concat())
            })
            .collect();
        p::message(&[
            p::bytes(1, &p::int32(1, *self.list_code.lock().unwrap())),
            p::uint(3, 7),
            p::bytes(
                14,
                &match &*self.list_bytes.lock().unwrap() {
                    Some(bytes) => bytes.clone(),
                    None => p::buffer(&items.concat()),
                },
            ),
        ])
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
        let text = |number, value: &[u8]| p::bytes(number, &p::bytes(1, value));
        let contact = p::message(&[
            text(1, ROOM.as_bytes()),
            text(2, b"Synthetic group"),
            p::uint(7, u32::MAX.into()),
            p::uint(8, 2),
            p::uint(9, 3),
            p::uint(85, 1),
        ])?;
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &contact),
            p::bytes(4, &[0]),
        ])
    }
    fn group_pin_change_raw(
        &self,
        _: &mut AccountState,
        room: &str,
        change: &GroupPinChange,
    ) -> Result<Vec<u8>> {
        assert_eq!(room, ROOM);
        let answer = self.next.lock().unwrap().take();
        if matches!(answer, Some(Answer::NotSubmitted)) {
            return Err(
                anyhow::anyhow!("stopped").context(wechat_protocol::NativeRequestNotSubmitted)
            );
        }
        self.sent.lock().unwrap().push(change.clone());
        let code = match answer {
            Some(Answer::Refused) => -1,
            Some(Answer::Lost { applied }) => {
                if applied {
                    self.apply(change);
                }
                bail!("the reply was lost")
            }
            Some(Answer::ListRefused) => {
                *self.list_code.lock().unwrap() = -1;
                self.apply(change);
                0
            }
            _ => {
                self.apply(change);
                0
            }
        };
        p::message(&[p::bytes(1, &p::int32(1, code))])
    }
}

/// An account in one joined group, on a scripted server.
fn joined() -> (tempfile::TempDir, Arc<Core>, Arc<Server>) {
    let (temp, mut core) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fields = [
        ("local_type", "1"),
        ("flag", "3"),
        ("delete_flag", "0"),
        ("is_in_chat_room", "1"),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: ROOM.into(),
            fields: fields
                .into_iter()
                .map(|(k, v)| (k.into(), SqlValue::Integer(v.into())))
                .collect(),
        },
        &core.write_options("one", "room-fixture").unwrap(),
    )
    .unwrap();
    let server = Arc::new(Server::default());
    let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
    shared.upstream = server.clone();
    (temp, core, server)
}

fn pin_of(server_id: u64, message_type: u32, summary: &str, sender: &str) -> GroupPinChange {
    GroupPinChange::Pin {
        server_id,
        message_type,
        summary: summary.into(),
        sender: sender.into(),
    }
}

fn request(message_id: &str) -> GroupPinRequest {
    GroupPinRequest {
        message_id: message_id.into(),
        replace_earliest: None,
    }
}

/// Server IDs of the pins saved in the profile.
fn saved_pins(core: &Core) -> Vec<u64> {
    let record = core
        .profile_reader("one")
        .unwrap()
        .group_detail_record(ROOM)
        .unwrap();
    let list = wechat_profile::group_detail_pin_list(&record).unwrap();
    let pins = wechat_protocol::decode_group_pin_list(&list).unwrap();
    pins.iter().map(|pin| pin.server_id).collect()
}

fn queued_refreshes(core: &Core) -> usize {
    core.store.incoming_group_refreshes("one").unwrap().len()
}

/// Store one message and return its API ID.
fn message(core: &Core, kind: u32, from: &str, to: &str, body: &str, server_id: u64) -> String {
    let command = add(kind, from, to, body.as_bytes(), server_id, 300);
    core.apply_sync_command("one", &command, "x", "live")
        .unwrap();
    let chat = if from == OWN { to } else { from };
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(chat, &server_id.to_string(), Some(OWN))
        .unwrap();
    crate::message_id(&rows[0].id).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_pinned_once_and_unpinned_by_its_pin_id() {
    let (_temp, core, server) = joined();
    let theirs = message(&core, 1, ROOM, OWN, "peer:\nhello all", 900);
    let mine = message(&core, 1, OWN, ROOM, "mine", 901);

    let pin = core
        .pin_group_message("one", ROOM, &request(&theirs))
        .await
        .unwrap();
    assert_eq!(
        pin,
        GroupPin {
            id: 4,
            message_id: Some(theirs.clone()),
            server_id: "900".into(),
            message_type: 1,
            summary: "hello all".into(),
            sender_id: Some("peer".into()),
            pinned_by_id: "peer".into(),
        }
    );
    // Already pinned: the same pin, and nothing is sent.
    let again = core
        .pin_group_message("one", ROOM, &request(&theirs))
        .await
        .unwrap();
    assert_eq!(again, pin);
    core.pin_group_message("one", ROOM, &request(&mine))
        .await
        .unwrap();
    assert_eq!(
        server.sent(),
        [
            pin_of(900, 1, "hello all", "peer"),
            pin_of(901, 1, "mine", OWN),
        ]
    );

    // A pinned message this account has no copy of is listed without its ID,
    // and one WeChat names no sender for without its sender.
    server.apply(&pin_of(902, 49, "a link", ""));
    // A group change under way compares this value when it finishes, so
    // reading and saving the pins must not change it.
    core.mark_group_revision("one", ROOM, "change-under-way")
        .unwrap();
    let listed = core.group_pins("one", ROOM).await.unwrap().items;
    assert_eq!(
        listed.iter().map(|pin| pin.id).collect::<Vec<_>>(),
        [4, 5, 6]
    );
    assert_eq!(listed[1].sender_id.as_deref(), Some(OWN));
    assert_eq!(
        (&listed[2].message_id, &listed[2].sender_id),
        (&None, &None)
    );

    assert_eq!(saved_pins(&core), [900, 901, 902]);
    let revision = core.group_revision("one", ROOM).unwrap();
    assert_eq!(revision.as_deref(), Some(b"change-under-way".as_slice()));

    core.unpin_group_message("one", ROOM, 4).await.unwrap();
    core.unpin_group_message("one", ROOM, 6).await.unwrap();
    assert_eq!(
        server.sent()[2..],
        [900, 902].map(|server_id| GroupPinChange::Unpin { server_id })
    );
    assert_eq!(saved_pins(&core), [901]);
    let gone = core.unpin_group_message("one", ROOM, 4).await.unwrap_err();
    assert!(codes::GROUP_PIN_NOT_FOUND.is(&gone));
    assert_eq!(server.sent().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_decides_the_outcome_of_a_lost_reply() {
    let (_temp, core, server) = joined();
    let id = message(&core, 1, ROOM, OWN, "peer:\nhello", 900);

    server.answer_next(Answer::NotSubmitted);
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(error.is::<wechat_protocol::NativeRequestNotSubmitted>());
    assert!(server.sent().is_empty());

    server.answer_next(Answer::Refused);
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_REJECTED.is(&error));

    server.answer_next(Answer::Lost { applied: false });
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_UNCERTAIN.is(&error));

    server.answer_next(Answer::Lost { applied: true });
    let pin = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap();
    assert_eq!(server.sent().len(), 3);

    server.answer_next(Answer::Lost { applied: false });
    let error = core
        .unpin_group_message("one", ROOM, pin.id)
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_UNCERTAIN.is(&error));
    server.answer_next(Answer::Lost { applied: true });
    core.unpin_group_message("one", ROOM, pin.id).await.unwrap();
    assert!(core.group_pins("one", ROOM).await.unwrap().items.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_supported_messages_of_the_joined_group_can_be_pinned() {
    let (_temp, core, server) = joined();
    let transfer = "peer:\n<msg><appmsg><title>t</title><type>2000</type></appmsg></msg>";
    let transfer = message(&core, 49, ROOM, OWN, transfer, 900);
    let error = core
        .pin_group_message("one", ROOM, &request(&transfer))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_UNSUPPORTED_MESSAGE.is(&error), "{error:#}");
    let direct = message(&core, 1, "peer", OWN, "hello", 901);
    for id in [direct.as_str(), "nonsense"] {
        let error = core
            .pin_group_message("one", ROOM, &request(id))
            .await
            .unwrap_err();
        assert!(codes::MESSAGE_NOT_FOUND.is(&error), "{error:#}");
    }
    let recalled = message(&core, 1, ROOM, OWN, "peer:\noops", 902);
    core.apply_confirmed_recall("one", ROOM, "902", None, "live", "receipt")
        .unwrap();
    let error = core
        .pin_group_message("one", ROOM, &request(&recalled))
        .await
        .unwrap_err();
    assert!(codes::MESSAGE_RECALLED.is(&error), "{error:#}");
    let error = core.group_pins("one", "peer").await.unwrap_err();
    assert!(codes::INVALID_GROUP_IDENTITY.is(&error));
    let error = core.group_pins("one", "other@chatroom").await.unwrap_err();
    assert!(codes::GROUP_CONTACT_UNAVAILABLE.is(&error));
    assert!(server.sent().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_list_is_never_taken_for_an_empty_one() {
    let (_temp, core, server) = joined();
    let id = message(&core, 1, ROOM, OWN, "peer:\nhello", 900);
    server.answer_next(Answer::ListRefused);
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_UNCERTAIN.is(&error));
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PINS_UNAVAILABLE.is(&error));

    // An accepted reply whose list says it is 9 bytes long and carries one.
    *server.list_code.lock().unwrap() = 0;
    *server.list_bytes.lock().unwrap() = Some(vec![0x08, 9, 0x12, 1, 0x0a]);
    let error = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PINS_UNAVAILABLE.is(&error), "{error:#}");

    // A rejected session keeps its own error, which asks for a new login.
    *server.list_code.lock().unwrap() = wechat_protocol::ServiceRejected::SESSION_REJECTED;
    let error = core.group_pins("one", ROOM).await.unwrap_err();
    assert!(authentication_required(&error));
    assert!(!codes::GROUP_PINS_UNAVAILABLE.is_in(&error));
    assert_eq!(server.sent().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn history_that_cannot_be_read_blocks_neither_the_list_nor_an_unpin() {
    let (temp, core, server) = joined();
    let id = message(&core, 1, ROOM, OWN, "peer:\nhello", 900);
    let pin = core
        .pin_group_message("one", ROOM, &request(&id))
        .await
        .unwrap();
    let (location, _) = core.profile_location_keys("one").unwrap();
    let shard = location.root().join("db_storage/message/message_0.db");
    assert!(shard.starts_with(temp.path()));
    // Damage every page but the first, so that the file still opens with the
    // account's key and its tables can't be read.
    let mut bytes = std::fs::read(&shard).unwrap();
    assert!(bytes.len() > 4096);
    bytes[4096..].fill(0x55);
    for extra in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(shard.with_file_name(format!("message_0.db{extra}")));
    }
    std::fs::remove_file(&shard).unwrap();
    std::fs::write(&shard, bytes).unwrap();

    let listed = core.group_pins("one", ROOM).await.unwrap().items;
    assert_eq!(
        listed,
        [GroupPin {
            message_id: None,
            ..pin.clone()
        }]
    );
    core.unpin_group_message("one", ROOM, pin.id).await.unwrap();
    assert_eq!(server.sent()[1], GroupPinChange::Unpin { server_id: 900 });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sixth_pin_replaces_the_earliest_only_when_asked() {
    let (_temp, core, server) = joined();
    let ids: Vec<_> = (900..906)
        .map(|id| message(&core, 1, ROOM, OWN, &format!("peer:\nnote {id}"), id))
        .collect();
    let mut pins = vec![];
    for id in &ids[..5] {
        let pin = core.pin_group_message("one", ROOM, &request(id)).await;
        pins.push(pin.unwrap());
    }
    let error = core
        .pin_group_message("one", ROOM, &request(&ids[5]))
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_LIMIT_REACHED.is(&error));
    let limit = error.downcast_ref::<GroupPinLimit>().unwrap();
    assert_eq!(limit.earliest, pins[0]);
    // A message that already has a pin takes no other's place.
    let again = core.pin_group_message("one", ROOM, &request(&ids[0])).await;
    assert_eq!(again.unwrap(), pins[0]);
    assert_eq!(server.sent().len(), 5);

    let replacing = GroupPinRequest {
        replace_earliest: Some(true),
        ..request(&ids[5])
    };
    let sixth = core.pin_group_message("one", ROOM, &replacing).await;
    assert_eq!(sixth.unwrap().server_id, "905");
    // One pin request, and no unpin before it.
    assert_eq!(server.sent()[5..], [pin_of(905, 1, "note 905", "peer")]);
    assert_eq!(saved_pins(&core), [901, 902, 903, 904, 905]);
}

#[test]
fn a_pin_notice_is_stored_without_unread_and_refreshes_the_pins() {
    let (_temp, core, server) = joined();
    server.apply(&pin_of(900, 1, "hello", "peer"));
    let xml = "<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg><op>1</op>\
        <nickname>Peer</nickname><username>peer</username></mmchatroomtopmsg></sysmsg>";
    let command = add(10002, ROOM, OWN, xml.as_bytes(), 910, 300);
    for _ in 0..2 {
        core.apply_sync_command("one", &command, "projected:batch:0", "live")
            .unwrap();
    }
    let reader = core.profile_reader("one").unwrap();
    let rows = reader
        .messages_by_server_id(ROOM, "910", Some(OWN))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].local_type, "10000");
    assert_eq!(rows[0].content.text.as_deref(), Some(xml));
    let id = crate::message_id(&rows[0].id).unwrap();
    let shown = core.message("one", &id).unwrap();
    assert_eq!(shown["body"], "\"Peer\" pinned a message to top");
    let threads = reader
        .threads(&wechat_profile::ListQuery {
            search: Some(ROOM.into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(threads.items[0].unread_count, Some(0));

    assert!(saved_pins(&core).is_empty());
    assert_eq!(queued_refreshes(&core), 1);
    // One refresh serves every notice that arrives before it starts.
    let command = add(10002, ROOM, OWN, xml.as_bytes(), 911, 301);
    core.apply_sync_command("one", &command, "projected:batch:1", "live")
        .unwrap();
    assert_eq!(queued_refreshes(&core), 1);
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 1);
    assert_eq!(saved_pins(&core), [900]);

    // Recalling a pinned message refreshes the pins, and another doesn't.
    server.pins.lock().unwrap().clear();
    message(&core, 1, ROOM, OWN, "peer:\nhello", 900);
    message(&core, 1, ROOM, OWN, "peer:\nother", 901);
    for (server_id, queued) in [("901", 0), ("900", 1)] {
        core.apply_confirmed_recall("one", ROOM, server_id, None, "live", server_id)
            .unwrap();
        assert_eq!(queued_refreshes(&core), queued, "{server_id}");
    }
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 1);
    assert!(saved_pins(&core).is_empty());
}

const NOTICE: &str = "<sysmsg type=\"mmchatroomtopmsg\"><mmchatroomtopmsg><op>1</op>\
    <nickname>Peer</nickname><username>peer</username></mmchatroomtopmsg></sysmsg>";

/// Content of the stored messages with this server ID.
fn stored(core: &Core, server_id: &str) -> Vec<Option<String>> {
    let rows = core
        .profile_reader("one")
        .unwrap()
        .messages_by_server_id(ROOM, server_id, Some(OWN))
        .unwrap();
    rows.into_iter().map(|row| row.content.text).collect()
}

#[test]
fn a_pin_notice_already_in_the_profile_keeps_its_row() {
    let (_temp, core, _server) = joined();
    // A row this command didn't write, with other text and another time, as
    // the official client could have left it.
    message(&core, 10000, ROOM, OWN, "saved earlier", 910);
    let command = add(10002, ROOM, OWN, NOTICE.as_bytes(), 910, 301);
    core.apply_sync_command("one", &command, "projected:batch:0", "live")
        .unwrap();
    assert_eq!(stored(&core, "910"), [Some("saved earlier".to_string())]);
    let handled = core.store.runtime("one", "projected:batch:0").unwrap();
    assert_eq!(handled.as_deref(), Some(b"1".as_slice()));
    assert_eq!(queued_refreshes(&core), 1);
}

#[test]
fn a_pin_notice_without_an_identity_is_skipped_and_still_refreshes_the_pins() {
    // Field 13, the sequence, is the last field of the fixture.
    let mut no_sequence = add(10002, ROOM, OWN, NOTICE.as_bytes(), 910, 300);
    assert!(no_sequence.payload.ends_with(&[0x68, 9]));
    no_sequence.payload.truncate(no_sequence.payload.len() - 2);
    let no_server_id = add(10002, ROOM, OWN, NOTICE.as_bytes(), 0, 300);
    for command in [no_sequence, no_server_id] {
        let (_temp, core, _server) = joined();
        core.apply_sync_command("one", &command, "projected:batch:0", "live")
            .unwrap();
        assert!(stored(&core, "910").is_empty());
        let skipped = "skipped-control:projected:batch:0";
        assert!(core.store.runtime("one", skipped).unwrap().is_some());
        assert_eq!(queued_refreshes(&core), 1);
    }
}

#[test]
fn a_refresh_is_shared_only_while_it_can_still_fetch_the_new_pins() {
    let (_temp, core, _server) = joined();
    let queue = |source: &str| {
        core.queue_group_detail_refresh("one", ROOM, source, "live")
            .unwrap();
        queued_refreshes(&core)
    };
    assert_eq!(queue("first"), 1);
    assert_eq!(queue("second"), 1);

    // Its details were already fetched, before this change.
    let (key, sealed) = core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .remove(0);
    let raw = core.vault.open_record("one", &key, &sealed).unwrap();
    let mut job: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    job["detail_raw"] = serde_json::json!([1]);
    let sealed = core
        .vault
        .seal("one", &key, &serde_json::to_vec(&job).unwrap())
        .unwrap();
    core.store.put_runtime("one", &key, &sealed).unwrap();
    assert_eq!(queue("third"), 2);
    assert_eq!(queue("fourth"), 2);

    // A refresh from before a logout is dropped, so it serves nothing new.
    core.store
        .put_runtime("one", "logout-epoch", b"new epoch")
        .unwrap();
    assert_eq!(queue("fifth"), 3);
    assert_eq!(queue("sixth"), 3);
}

#[test]
fn pins_changed_while_offline_are_saved_from_catch_up() {
    let text = |number, value: &[u8]| p::bytes(number, &p::bytes(1, value));
    // WeChat sends the changed group, whose field 64 is the details' version,
    // a notice, or both.
    let group = p::message(&[
        text(1, ROOM.as_bytes()),
        text(2, b"Synthetic group"),
        p::uint(7, u32::MAX.into()),
        p::uint(8, 2),
        p::uint(9, 3),
        p::uint(64, 7),
        p::uint(85, 1),
    ])
    .unwrap();
    let group = wechat_protocol::wire::SyncCommand {
        id: 2,
        payload: group,
    };
    let notice = add(10002, ROOM, OWN, NOTICE.as_bytes(), 910, 300);
    for commands in [&[&group][..], &[&notice], &[&notice, &group]] {
        let (_temp, core, server) = joined();
        server.apply(&pin_of(900, 1, "hello", "peer"));
        for (index, command) in commands.iter().enumerate() {
            let receipt = format!("projected:batch:{index}");
            core.apply_sync_command("one", command, &receipt, "catchup")
                .unwrap();
        }
        assert!(saved_pins(&core).is_empty());
        core.refresh_incoming_groups("one", true).unwrap();
        assert_eq!(saved_pins(&core), [900]);
        assert_eq!(queued_refreshes(&core), 0);
    }
}
