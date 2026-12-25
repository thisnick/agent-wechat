//! Managing a group against a scripted server: what is sent, and that only a
//! group that shows the change counts as changed. All data is synthetic.
use super::super::tests::fixture;
use super::*;
use std::sync::Mutex;
use wechat_profile::ContactProjection;

const ROOM: &str = "synthetic@chatroom";

/// How the server answers changes; otherwise it applies them.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Applied,
    /// The request is accepted and the change isn't made.
    Ignored,
    Refused,
    /// The change is made, and its reply is lost.
    Lost,
    /// The reply is lost, and the change isn't made.
    LostUnmade,
    NotSubmitted,
}

struct Server {
    answer: Mutex<Answer>,
    administrator: Mutex<bool>,
    access: Mutex<u64>,
    /// WeChat's result code for the group's record.
    record_code: Mutex<u8>,
    /// The CGI of each change.
    sent: Mutex<Vec<u16>>,
    /// Runs while the next lookup of the group's record is on the network.
    during_lookup: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_room_receipt(
        &self,
        _: &mut AccountState,
        room: &str,
        version: u32,
    ) -> Result<wechat_protocol::MetadataReply<RoomRoster>> {
        assert_eq!((room, version), (ROOM, 0));
        let flags = if *self.administrator.lock().unwrap() {
            0x801
        } else {
            1
        };
        let row = |id: &str, flags| {
            p::bytes(2, &[p::bytes(1, id.as_bytes()), p::uint(6, flags)].concat())
        };
        let rows = [p::uint(1, 2), row("synthetic_self", 1), row("peer", flags)];
        // No administrator list, as when the last one is removed.
        let raw = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(3, 9),
            p::bytes(4, &rows.concat()),
            p::bytes(5, b"synthetic_self"),
            p::uint(6, 2),
            p::bytes(7, &p::bytes(1, b"synthetic_self")),
            p::bytes(7, &p::bytes(1, b"peer")),
        ])?;
        let value = wechat_protocol::wire::decode_room(&raw, room)?;
        Ok(wechat_protocol::MetadataReply { value, raw })
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        assert_eq!(ids, [ROOM]);
        if let Some(then) = self.during_lookup.lock().unwrap().take() {
            then();
        }
        let contact = p::message(&[
            p::bytes(1, &p::bytes(1, ROOM.as_bytes())),
            p::bytes(2, &p::bytes(1, b"Synthetic group")),
            p::uint(7, u32::MAX.into()),
            p::uint(8, 2),
            p::uint(9, 3),
            p::uint(56, *self.access.lock().unwrap()),
            p::uint(85, 1),
        ])?;
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &contact),
            p::bytes(4, &[*self.record_code.lock().unwrap()]),
        ])
    }
    fn group_mutation_raw(&self, _: &mut AccountState, request: &GroupRpc) -> Result<Vec<u8>> {
        let answer = *self.answer.lock().unwrap();
        if answer == Answer::NotSubmitted {
            return Err(
                anyhow::anyhow!("stopped").context(wechat_protocol::NativeRequestNotSubmitted)
            );
        }
        self.sent.lock().unwrap().push(request.cgi);
        if matches!(answer, Answer::Applied | Answer::Lost) {
            match request.cgi {
                681 => {
                    let on = wechat_protocol::group_join_approval_request(ROOM, true)?;
                    *self.access.lock().unwrap() = if request.body == on.body { 2 } else { 0 };
                }
                cgi => *self.administrator.lock().unwrap() = cgi == 889,
            }
        }
        ensure!(
            !matches!(answer, Answer::Lost | Answer::LostUnmade),
            "the reply was lost"
        );
        let status = if answer == Answer::Refused { -1 } else { 0 };
        if request.cgi == 681 {
            // The item is refused inside a reply that says 0.
            let code = p::varint(i64::from(status) as u64);
            let item = [p::uint(1, 1), p::bytes(2, &code), p::bytes(3, b"")];
            return p::message(&[p::uint(1, 0), p::bytes(2, &item.concat())]);
        }
        p::message(&[p::bytes(1, &p::int32(1, status))])
    }
}

fn joined(administrator: bool) -> (tempfile::TempDir, Arc<Core>, Arc<Server>) {
    let (temp, mut core) = fixture();
    super::super::tests::make_group(&core);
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
    let server = Arc::new(Server {
        answer: Mutex::new(Answer::Applied),
        administrator: Mutex::new(administrator),
        access: Mutex::new(0),
        record_code: Mutex::new(0),
        sent: Mutex::default(),
        during_lookup: Mutex::default(),
    });
    let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
    shared.upstream = server.clone();
    (temp, core, server)
}

fn saved(core: &Core, field: &str) -> Value {
    core.group_info("one", ROOM).unwrap()[field].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_administrator_is_added_and_removed_once_and_saved() {
    let (_temp, core, server) = joined(false);
    let set = |administrator| core.set_group_administrator("one", ROOM, "peer", administrator);
    for _ in 0..2 {
        assert_eq!(set(true).await.unwrap().administrator_ids, ["peer"]);
    }
    assert_eq!(*server.sent.lock().unwrap(), [889]);
    for _ in 0..2 {
        assert!(set(false).await.unwrap().administrator_ids.is_empty());
    }
    assert_eq!(*server.sent.lock().unwrap(), [889, 259]);
    let stranger = core.set_group_administrator("one", ROOM, "stranger", true);
    let error = stranger.await.unwrap_err();
    assert!(codes::GROUP_MEMBER_NOT_FOUND.is(&error));
    assert_eq!(server.sent.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_an_administrator_corrects_a_saved_list_that_still_has_them() {
    let (_temp, core, server) = joined(false);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let list = wechat_profile::NativeRosterPatch {
        username: ROOM.into(),
        members: vec![],
        complete_roster: false,
        administrator_ids: Some(vec!["peer".into()]),
    };
    let options = core.write_options("one", "stale-list").unwrap();
    wechat_profile::apply_native_roster_patch(&location, &keys, &list, &options).unwrap();
    assert_eq!(saved(&core, "administratorIds"), json!(["peer"]));
    core.set_group_administrator("one", ROOM, "peer", false)
        .await
        .unwrap();
    assert_eq!(saved(&core, "administratorIds"), json!([]));
    assert!(server.sent.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn join_approval_is_set_once_and_saved() {
    let (_temp, core, server) = joined(false);
    for required in [true, false] {
        for _ in 0..2 {
            let set = core.set_group_join_approval("one", ROOM, required);
            assert_eq!(set.await.unwrap(), GroupJoinApproval { required });
            assert_eq!(saved(&core, "joinApproval"), json!(required));
        }
    }
    assert_eq!(*server.sent.lock().unwrap(), [681, 681]);
}

#[tokio::test(flavor = "multi_thread")]
async fn join_approval_is_not_read_from_a_refused_record() {
    let (_temp, core, server) = joined(false);
    *server.record_code.lock().unwrap() = 1;
    let off = core.set_group_join_approval("one", ROOM, false).await;
    assert!(codes::GROUP_CONTACT_UNAVAILABLE.is(&off.unwrap_err()));
    assert!(server.sent.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_change_the_group_shows_is_a_success() {
    let (_temp, core, server) = joined(false);
    for (answer, expected) in [
        (Answer::Refused, Some(codes::GROUP_CHANGE_REJECTED)),
        (Answer::Ignored, Some(codes::GROUP_CHANGE_UNCERTAIN)),
        (Answer::LostUnmade, Some(codes::GROUP_CHANGE_UNCERTAIN)),
        (Answer::Lost, None),
    ] {
        *server.answer.lock().unwrap() = answer;
        let administrator = core
            .set_group_administrator("one", ROOM, "peer", true)
            .await
            .err();
        let approval = core.set_group_join_approval("one", ROOM, true).await.err();
        for error in [administrator, approval] {
            assert_eq!(error.is_some(), expected.is_some());
            if let (Some(error), Some(code)) = (error, expected) {
                assert!(code.is(&error), "{error:#}");
            }
        }
    }
    assert_eq!(server.sent.lock().unwrap().len(), 8);

    *server.answer.lock().unwrap() = Answer::NotSubmitted;
    let stopped = core.set_group_join_approval("one", ROOM, false).await;
    let error = stopped.unwrap_err();
    assert!(error.is::<wechat_protocol::NativeRequestNotSubmitted>());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_older_than_a_newly_saved_change_is_not_saved() {
    let (_temp, core, server) = joined(false);
    *server.access.lock().unwrap() = 2;
    let writer = core.clone();
    *server.during_lookup.lock().unwrap() = Some(Box::new(move || {
        writer.mark_group_revision("one", ROOM, "newer").unwrap();
    }));
    let name = saved(&core, "name");
    core.set_group_join_approval("one", ROOM, true)
        .await
        .unwrap();
    assert_eq!(saved(&core, "name"), name);
    assert_ne!(saved(&core, "joinApproval"), json!(true));
    core.set_group_join_approval("one", ROOM, true)
        .await
        .unwrap();
    assert_eq!(saved(&core, "joinApproval"), json!(true));
}
