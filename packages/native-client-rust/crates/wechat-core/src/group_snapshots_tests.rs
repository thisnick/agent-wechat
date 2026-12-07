use super::super::tests::fixture;
use super::*;

const ROOM: &str = "synthetic@chatroom";

/// WeChat's current copy of the group, joined (flag 0x2) and holding the
/// primary flags given, with an avatar buffer, three members and one member
/// entry that the write must not send.
struct GroupSnapshot(std::sync::atomic::AtomicU64);
impl crate::upstream::Upstream for GroupSnapshot {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        assert_eq!(ids, [ROOM]);
        let mut fields = vec![
            p::bytes(1, &p::bytes(1, ROOM.as_bytes())),
            p::bytes(2, &p::bytes(1, b"Hiking")),
            p::bytes(6, &p::buffer(b"avatar")),
            p::uint(7, u64::from(u32::MAX)),
            p::uint(8, self.0.load(std::sync::atomic::Ordering::SeqCst)),
            p::bytes(10, &p::bytes(1, b"Old")),
            p::uint(14, 3),
            p::bytes(15, &p::bytes(1, b"member")),
            p::uint(82, u64::MAX),
            p::uint(83, 0),
            p::bytes(123, b"preserve unknown"),
        ];
        for n in [3, 4, 11, 12] {
            fields.push(p::bytes(n, &p::bytes(1, b"")));
        }
        for n in [5, 9, 13] {
            fields.push(p::uint(n, 0));
        }
        p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &p::message(&fields)?),
            p::uint(4, 0),
        ])
    }
}

fn oplog_reply(code: i32) -> Vec<u8> {
    let result = p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(code as i64 as u64))]);
    p::message(&[p::int32(1, 0), p::bytes(2, &result.unwrap())]).unwrap()
}

fn sent(rpc: &GroupRpc) -> Vec<p::Field> {
    assert_eq!((rpc.cgi, rpc.opcode), (681, Some(2)));
    let outer = p::decode(&rpc.body).unwrap();
    let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
    let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
    p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap()
}

fn text(core: &Core, column: &str) -> SqlValue {
    core.group_contact("one", ROOM).unwrap().raw_fields[column].clone()
}

#[test]
fn group_remark_and_save_to_contacts_save_only_what_wechat_accepted() {
    let (_temp, mut core) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let joined = [
        ("local_type", SqlValue::Integer("2".into())),
        ("flag", SqlValue::Integer("2".into())),
        ("delete_flag", SqlValue::Integer("0".into())),
        ("is_in_chat_room", SqlValue::Integer("1".into())),
    ];
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: ROOM.into(),
            fields: joined.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        },
        &core.write_options("one", "room-fixture").unwrap(),
    )
    .unwrap();
    let snapshot = Arc::new(GroupSnapshot(2.into()));
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = snapshot.clone();

    let remark = GroupMutation::Remark {
        group_id: ROOM.into(),
        remark: "Weekend hikes".into(),
    };
    let (operation, created) = core.admit_group("one", remark, "remark-1").unwrap();
    assert!(created);
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            let fields = sent(rpc);
            let remark = p::decode(p::data(&fields, 10).unwrap()).unwrap();
            assert_eq!(p::data(&remark, 1).unwrap(), b"Weekend hikes");
            assert_eq!(p::data(&fields, 6).unwrap(), p::uint(1, 0));
            assert_eq!(p::scalar(&fields, 14).unwrap(), 0);
            assert!(p::optional(&fields, 15).unwrap().is_none());
            assert_eq!(p::data(&fields, 123).unwrap(), b"preserve unknown");
            Ok(oplog_reply(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["action"], "remark");
    assert_eq!(
        text(&core, "remark"),
        SqlValue::Text("Weekend hikes".into())
    );
    assert_eq!(
        text(&core, "remark_quan_pin"),
        SqlValue::Text(String::new())
    );
    // Clearing the remark sends it empty and saves it empty.
    let clear = GroupMutation::Remark {
        group_id: ROOM.into(),
        remark: String::new(),
    };
    let (operation, _) = core.admit_group("one", clear, "remark-clear").unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            let remark = p::decode(p::data(&sent(rpc), 10).unwrap()).unwrap();
            assert_eq!(p::data(&remark, 1).unwrap(), b"");
            Ok(oplog_reply(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(text(&core, "remark"), SqlValue::Text(String::new()));

    // A rejected write leaves the saved flags alone.
    let save = |saved| GroupMutation::SaveToContacts {
        group_id: ROOM.into(),
        saved,
    };
    let (operation, _) = core
        .admit_group("one", save(true), "save-rejected")
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, _| Ok(oplog_reply(-1)))
        .unwrap();
    assert_eq!(done.state, "failed");
    assert_eq!(text(&core, "flag"), SqlValue::Integer("2".into()));

    // WeChat's copy is pinned (0x800) but the profile has not heard yet:
    // the write sends WeChat's flags, and the profile changes only bit 0x1.
    snapshot.0.store(0x802, std::sync::atomic::Ordering::SeqCst);
    let (operation, _) = core.admit_group("one", save(true), "save-1").unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            assert_eq!(p::scalar(&sent(rpc), 8).unwrap(), 0x803);
            Ok(oplog_reply(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(text(&core, "flag"), SqlValue::Integer("3".into()));
    assert_eq!(text(&core, "local_type"), SqlValue::Integer("1".into()));
    wechat_profile::apply_group_patch(
        &location,
        &keys,
        &GroupProjection {
            username: ROOM.into(),
            fields: RawFields::new(),
            detail_fields: None,
            members: vec![],
            complete_roster: false,
        },
        &core.write_options("one", "room-catalog").unwrap(),
    )
    .unwrap();
    assert_eq!(
        core.group_info("one", ROOM).unwrap()["savedToContacts"],
        true
    );

    // A text announcement WeChat accepts is saved where a refresh saves it.
    let announce = GroupMutation::SetAnnouncement {
        group_id: ROOM.into(),
        text: "Hike on Saturday".into(),
    };
    let (operation, _) = core.admit_group("one", announce, "announce-1").unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            assert_eq!(rpc.cgi, 993);
            Ok(p::bytes(1, &p::int32(1, 0)))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(
        core.group_info("one", ROOM).unwrap()["announcement"],
        "Hike on Saturday"
    );

    // WeChat now reports the group saved, and a refresh stores local_type 1
    // for it. A saved group still takes changes; removing it from Contacts
    // stores local_type 3, as Linux does, and it still takes changes after.
    snapshot.0.store(3, std::sync::atomic::Ordering::SeqCst);
    let (operation, _) = core.admit_group("one", save(false), "unsave-1").unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, rpc| {
            assert_eq!(p::scalar(&sent(rpc), 8).unwrap(), 2);
            Ok(oplog_reply(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["profileProjection"], "complete");
    assert_eq!(text(&core, "flag"), SqlValue::Integer("2".into()));
    assert_eq!(text(&core, "local_type"), SqlValue::Integer("3".into()));
    snapshot.0.store(2, std::sync::atomic::Ordering::SeqCst);
    let again = GroupMutation::Remark {
        group_id: ROOM.into(),
        remark: "Hikes".into(),
    };
    assert!(core.admit_group("one", again, "remark-2").unwrap().1);
    // A retry with the same key returns the original operation unsent.
    let (again, created) = core.admit_group("one", save(true), "save-1").unwrap();
    assert!(!created);
    core.execute_group("one", &again.id, |_, _| panic!("must not resubmit"))
        .unwrap();
}
