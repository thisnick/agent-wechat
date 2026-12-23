//! Pinning group messages against a scripted server: what is sent, when
//! nothing is sent, and how a refusal and a lost reply are reported. All data
//! is synthetic.
use super::super::tests::fixture;
use super::*;
use crate::runtime::sync_projection::encrypted_roundtrip::add;
use std::sync::Mutex;
use wechat_profile::{ContactProjection, SqlValue};
use wechat_protocol::GroupPinAction;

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
    pins: Mutex<Vec<(i32, GroupPinChange)>>,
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
        match change.action {
            GroupPinAction::Pin => {
                let id = pins.len() as i32 + 4;
                pins.push((id, change.clone()));
            }
            GroupPinAction::Unpin => pins.retain(|(_, pin)| pin.server_id != change.server_id),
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
                let item = [
                    p::int32(1, *id),
                    p::bytes(2, b"peer"),
                    p::uint(3, pin.server_id),
                    p::int32(4, pin.message_type),
                    p::bytes(5, pin.summary.as_bytes()),
                    p::bytes(6, pin.sender.as_bytes()),
                ];
                p::bytes(1, &item.concat())
            })
            .collect();
        p::message(&[
            p::bytes(1, &p::int32(1, *self.list_code.lock().unwrap())),
            p::bytes(
                14,
                &match &*self.list_bytes.lock().unwrap() {
                    Some(bytes) => bytes.clone(),
                    None => p::buffer(&items.concat()),
                },
            ),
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
async fn a_text_message_is_pinned_once_and_unpinned_by_its_pin_id() {
    let (_temp, core, server) = joined();
    let theirs = message(&core, 1, ROOM, OWN, "peer:\nhello all", 900);
    let mine = message(&core, 1, OWN, ROOM, "mine", 901);

    let pin = core.pin_group_message("one", ROOM, &theirs).await.unwrap();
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
    let again = core.pin_group_message("one", ROOM, &theirs).await.unwrap();
    assert_eq!(again, pin);
    core.pin_group_message("one", ROOM, &mine).await.unwrap();
    assert_eq!(
        server.sent(),
        [
            GroupPinChange::pin(900, 1, "hello all".into(), "peer".into(), 300),
            GroupPinChange::pin(901, 1, "mine".into(), OWN.into(), 300),
        ]
    );

    // A pinned message this account has no copy of is listed without its ID,
    // and one WeChat names no sender for without its sender.
    server.apply(&GroupPinChange::pin(
        902,
        49,
        "a link".into(),
        String::new(),
        0,
    ));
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

    core.unpin_group_message("one", ROOM, 4).await.unwrap();
    core.unpin_group_message("one", ROOM, 6).await.unwrap();
    let unpins: Vec<_> = server.sent()[2..]
        .iter()
        .map(|c| (c.action, c.server_id, c.message_type, c.created_at))
        .collect();
    assert_eq!(
        unpins,
        [
            (GroupPinAction::Unpin, 900, 1, 300),
            (GroupPinAction::Unpin, 902, 49, 0),
        ]
    );
    let gone = core.unpin_group_message("one", ROOM, 4).await.unwrap_err();
    assert!(codes::GROUP_PIN_NOT_FOUND.is(&gone));
    assert_eq!(server.sent().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_decides_the_outcome_of_a_lost_reply() {
    let (_temp, core, server) = joined();
    let id = message(&core, 1, ROOM, OWN, "peer:\nhello", 900);

    server.answer_next(Answer::NotSubmitted);
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
    assert!(error.is::<wechat_protocol::NativeRequestNotSubmitted>());
    assert!(server.sent().is_empty());

    server.answer_next(Answer::Refused);
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
    assert!(codes::GROUP_PIN_REJECTED.is(&error));

    server.answer_next(Answer::Lost { applied: false });
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
    assert!(codes::GROUP_PIN_UNCERTAIN.is(&error));

    server.answer_next(Answer::Lost { applied: true });
    let pin = core.pin_group_message("one", ROOM, &id).await.unwrap();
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
async fn only_text_messages_of_the_joined_group_can_be_pinned() {
    let (_temp, core, server) = joined();
    let sticker = message(&core, 47, ROOM, OWN, "peer:\n<msg><emoji/></msg>", 900);
    let error = core
        .pin_group_message("one", ROOM, &sticker)
        .await
        .unwrap_err();
    assert!(codes::GROUP_PIN_UNSUPPORTED_MESSAGE.is(&error), "{error:#}");
    let direct = message(&core, 1, "peer", OWN, "hello", 901);
    for id in [direct.as_str(), "nonsense"] {
        let error = core.pin_group_message("one", ROOM, id).await.unwrap_err();
        assert!(codes::MESSAGE_NOT_FOUND.is(&error), "{error:#}");
    }
    let recalled = message(&core, 1, ROOM, OWN, "peer:\noops", 902);
    core.apply_confirmed_recall("one", ROOM, "902", None, "live", "receipt")
        .unwrap();
    let error = core
        .pin_group_message("one", ROOM, &recalled)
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
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
    assert!(codes::GROUP_PIN_UNCERTAIN.is(&error));
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
    assert!(codes::GROUP_PINS_UNAVAILABLE.is(&error));

    // An accepted reply whose list says it is 9 bytes long and carries one.
    *server.list_code.lock().unwrap() = 0;
    *server.list_bytes.lock().unwrap() = Some(vec![0x08, 9, 0x12, 1, 0x0a]);
    let error = core.pin_group_message("one", ROOM, &id).await.unwrap_err();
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
    let pin = core.pin_group_message("one", ROOM, &id).await.unwrap();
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
    assert_eq!(server.sent()[1].created_at, 0);
}
