use super::*;
use std::sync::atomic::AtomicUsize;
pub(crate) fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let state = AccountState {
        schema: 1,
        device: DeviceProfile {
            device_id: vec![b'A'; 16],
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 7,
        own_username: "synthetic_self".into(),
        cookie: vec![1; 15],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: p::message(&[p::bytes(1, &p::buffer(b"a")), p::bytes(2, &p::buffer(b"b"))])
            .unwrap(),
        key_info: vec![4; 180],
        database_password: vec![42; 32],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    };
    core.configure_profile_format_key(&[9; 16]).unwrap();
    core.install_login_state("one", &state, None).unwrap();
    core.ensure_managed_profile("one", &state).unwrap();
    let (loc, keys) = core.profile_location_keys("one").unwrap();
    let o = core.write_options("one", "fixture").unwrap();
    for name in ["peer", "other"] {
        let fields = [
            ("local_type", SqlValue::Integer("1".into())),
            ("flag", SqlValue::Integer("1".into())),
            ("delete_flag", SqlValue::Integer("0".into())),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v))
        .collect();
        wechat_profile::apply_contact_patch(
            &loc,
            &keys,
            &ContactProjection {
                username: name.into(),
                fields,
            },
            &o,
        )
        .unwrap();
    }
    (temp, core)
}
fn create() -> GroupMutation {
    GroupMutation::Create {
        members: vec!["peer".into(), "other".into()],
        name: Some("Synthetic group".into()),
    }
}
fn set_delete_flag(core: &Core, name: &str, value: SqlValue) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: name.into(),
            fields: [("delete_flag".into(), value)].into_iter().collect(),
        },
        &core.write_options("one", "delete-flag-fixture").unwrap(),
    )
    .unwrap();
}
#[test]
fn null_delete_flags_allow_group_creation_and_member_addition() {
    let (_temp, core) = fixture();
    for name in ["peer", "other"] {
        set_delete_flag(&core, name, SqlValue::Null);
        assert_eq!(
            core.group_contact("one", name).unwrap().raw_fields["delete_flag"],
            SqlValue::Null
        );
    }
    assert!(core.admit_group("one", create(), "null-create").unwrap().1);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    wechat_profile::apply_contact_patch(
        &location,
        &keys,
        &ContactProjection {
            username: "synthetic@chatroom".into(),
            fields: [
                ("local_type".into(), SqlValue::Integer("2".into())),
                ("flag".into(), SqlValue::Integer("2".into())),
                ("delete_flag".into(), SqlValue::Null),
                ("is_in_chat_room".into(), SqlValue::Integer("1".into())),
            ]
            .into_iter()
            .collect(),
        },
        &core.write_options("one", "null-room-fixture").unwrap(),
    )
    .unwrap();
    let action = GroupMutation::AddMembers {
        group_id: "synthetic@chatroom".into(),
        members: vec!["peer".into()],
    };
    assert!(core.admit_group("one", action, "null-add").unwrap().1);
}
#[test]
fn deleted_or_malformed_contacts_still_fail_before_mutation_admission() {
    let (_temp, core) = fixture();
    for (index, flag) in [
        SqlValue::Integer("1".into()),
        SqlValue::Integer("-1".into()),
        SqlValue::Text("invalid".into()),
        SqlValue::Real("0.5".into()),
    ]
    .into_iter()
    .enumerate()
    {
        set_delete_flag(&core, "peer", flag.clone());
        assert_eq!(
            core.group_contact("one", "peer").unwrap().raw_fields["delete_flag"],
            flag
        );
        let visible = core
            .contacts("one", &wechat_profile::ListQuery::default())
            .unwrap();
        assert!(visible["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["id"] != "peer"));
        let key = format!("invalid-delete-{index}");
        let error = core.admit_group("one", create(), &key).unwrap_err();
        assert!(
            error.to_string().contains("ordinary_contact_required"),
            "case {index}: {error}"
        );
        assert!(core
            .store
            .group_mutation_by_key("one", &key, None)
            .unwrap()
            .is_none());
    }
}
fn created(malformed: bool) -> Vec<u8> {
    let sk = |s: &str| p::bytes(1, s.as_bytes());
    let mut member = vec![
        p::bytes(1, &sk("peer")),
        p::uint(2, 0),
        p::int32(6, 0),
        p::uint(12, 1),
    ];
    for n in [3, 4, 5, 9, 10, 11] {
        member.push(p::bytes(n, &sk("")));
    }
    let mut f = vec![
        p::bytes(1, &p::int32(1, 0)),
        p::uint(5, 2),
        p::bytes(6, &p::message(&member).unwrap()),
        p::bytes(7, &sk("synthetic@chatroom")),
        p::bytes(8, &p::uint(1, 0)),
    ];
    for n in [2, 3, 4] {
        f.push(p::bytes(n, &sk("Synthetic")));
    }
    if malformed {
        f.push(p::bytes(6, &p::bytes(1, &sk("other"))));
    }
    p::message(&f).unwrap()
}
#[test]
fn thread_pinning_uses_one_attempt_and_repairs_without_resending_or_overwriting_newer_state() {
    let (_temp, mut core) = fixture();
    set_delete_flag(&core, "peer", SqlValue::Null);
    struct Snapshot(u32);
    impl crate::upstream::Upstream for Snapshot {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            let mut f = vec![
                p::bytes(1, &p::bytes(1, ids[0].as_bytes())),
                p::uint(7, u32::MAX.into()),
                p::uint(8, self.0.into()),
                p::uint(82, u64::MAX),
                p::uint(83, 0),
            ];
            for n in [2, 3, 4, 10, 11, 12] {
                f.push(p::bytes(n, &p::bytes(1, b"")));
            }
            for n in [5, 9, 13, 14] {
                f.push(p::uint(n, 0));
            }
            f.push(p::bytes(6, &p::buffer(b"")));
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &p::message(&f)?),
                p::uint(4, 0),
            ])
        }
    }
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(Snapshot(0x201));
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "pin-fixture").unwrap();
    let reader = core.profile_reader("one").unwrap();
    let table = reader
        .schemas()
        .iter()
        .flat_map(|schema| &schema.tables)
        .find(|table| table.name == "SessionTable")
        .unwrap();
    let mut session: RawFields = table
        .columns
        .iter()
        .filter(|column| column.name != "username")
        .map(|column| (column.name.clone(), SqlValue::Null))
        .collect();
    session.insert("last_timestamp".into(), SqlValue::Integer("100".into()));
    session.insert("sort_timestamp".into(), SqlValue::Integer("100".into()));
    wechat_profile::apply_session_projection(&location, &keys, "peer", &session, &options).unwrap();
    let flag = |core: &Core| {
        integer(
            &core.group_contact("one", "peer").unwrap().raw_fields,
            "flag",
        )
        .unwrap()
    };
    for pinned in [true, false] {
        Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
            .unwrap()
            .upstream = Arc::new(Snapshot(if pinned { 0x201 } else { 0xa01 }));
        let action = GroupMutation::Pin {
            thread_id: "peer".into(),
            pinned,
        };
        let key = if pinned { "pin" } else { "unpin" };
        let (operation, created) = core.admit_group("one", action.clone(), key).unwrap();
        assert!(created);
        let done = core
            .execute_group("one", &operation.id, |_, rpc| {
                assert_eq!(rpc.opcode, Some(2));
                Ok(oplog(0))
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["profileProjection"], "complete");
        assert_eq!(done.result["crossDatabaseAtomic"], false);
        assert_eq!(flag(&core), if pinned { 0xa01 } else { 0x201 });
        assert_eq!(
            core.catalog_item("one", "threads", "peer").unwrap()["pinned"],
            pinned
        );
        let (replay, new) = core.admit_group("one", action, key).unwrap();
        assert!(!new);
        assert_eq!(replay.id, operation.id);
        core.execute_group("one", &replay.id, |_, _| panic!("replay must not resubmit"))
            .unwrap();
        assert!(core
            .admit_group(
                "one",
                GroupMutation::Pin {
                    thread_id: "peer".into(),
                    pinned: !pinned
                },
                key
            )
            .is_err());
    }
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(Snapshot(0x201));
    let action = GroupMutation::Pin {
        thread_id: "peer".into(),
        pinned: true,
    };
    let (uncertain, _) = core
        .admit_group("one", action.clone(), "unknown-pin")
        .unwrap();
    let done = core
        .execute_group("one", &uncertain.id, |_, _| bail!("response lost"))
        .unwrap();
    // Repeating a pin is harmless, so a lost reply is a retryable failure;
    // the same attempt is still never sent twice.
    assert_eq!(done.state, "failed");
    assert_eq!(done.result["retryable"], true);
    assert_eq!(flag(&core), 0x201);
    core.execute_group("one", &uncertain.id, |_, _| {
        panic!("must not retry unknown pin")
    })
    .unwrap();
    let (superseded, _) = core.admit_group("one", action, "old-pin").unwrap();
    let done = core
        .execute_group("one", &superseded.id, |_, _| {
            core.mark_group_revision("one", "peer", "newer-phone-receipt")?;
            Ok(oplog(0))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["profileProjection"], "pending");
    core.repair_group_mutations("one").unwrap();
    assert_eq!(flag(&core), 0x201);
    assert!(core
        .store
        .events("one", 0, 100)
        .unwrap()
        .iter()
        .any(|event| event.kind == "thread.updated"));
}
#[test]
fn direct_mute_and_unmute_preserve_other_flags_and_share_one_attempt_receipts() {
    let (_temp, mut core) = fixture();
    set_delete_flag(&core, "peer", SqlValue::Null);
    let flag = |core: &Core| {
        let contact = core.group_contact("one", "peer").unwrap();
        integer(&contact.raw_fields, "flag").unwrap()
    };
    let baseline = flag(&core);
    struct ContactSnapshot(u64);
    impl crate::upstream::Upstream for ContactSnapshot {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            let mut fields = vec![
                p::bytes(1, &p::bytes(1, ids[0].as_bytes())),
                p::uint(7, u64::from(u32::MAX)),
                p::uint(8, self.0),
                p::bytes(123, b"preserve unknown"),
            ];
            for n in [2, 3, 4, 10, 11, 12] {
                fields.push(p::bytes(n, &p::bytes(1, b"current metadata")));
            }
            for n in [5, 9, 13, 14] {
                fields.push(p::uint(n, 0));
            }
            fields.push(p::bytes(6, &p::buffer(b"")));
            p::message(&[
                p::bytes(1, &p::int32(1, 0)),
                p::uint(2, 1),
                p::bytes(3, &p::message(&fields)?),
                p::uint(4, 0),
            ])
        }
    }
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(ContactSnapshot(baseline as u64));
    for muted in [true, false] {
        let key = if muted {
            "direct-mute"
        } else {
            "direct-unmute"
        };
        let action = GroupMutation::Mute {
            thread_id: "peer".into(),
            muted,
        };
        let (operation, created) = core.admit_group("one", action.clone(), key).unwrap();
        assert!(created);
        let done = core
            .execute_group("one", &operation.id, |_, rpc| {
                assert_eq!(rpc.cgi, 681);
                assert_eq!(rpc.opcode, Some(2));
                let outer = p::decode(&rpc.body).unwrap();
                let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
                let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
                let payload = p::decode(&p::unbuffer(p::data(&item, 2).unwrap()).unwrap()).unwrap();
                assert_eq!(payload.len(), 15);
                assert_eq!(p::data(&payload, 123).unwrap(), b"preserve unknown");
                assert_eq!(p::scalar(&payload, 7).unwrap(), u64::from(u32::MAX));
                assert_eq!(
                    p::scalar(&payload, 8).unwrap(),
                    (baseline as u64 & !0x200) | if muted { 0x200 } else { 0 }
                );
                Ok(oplog(0))
            })
            .unwrap();
        assert_eq!(done.state, "succeeded");
        assert!(done.result["groupId"].is_null());
        assert_eq!(
            flag(&core),
            (baseline & !0x200) | if muted { 0x200 } else { 0 }
        );
        let (again, new) = core.admit_group("one", action, key).unwrap();
        assert!(!new);
        assert_eq!(again.id, operation.id);
        core.execute_group("one", &again.id, |_, _| panic!("must not resubmit"))
            .unwrap();
    }
    let (operation, _) = core
        .admit_group(
            "one",
            GroupMutation::Mute {
                thread_id: "peer".into(),
                muted: true,
            },
            "uncertain-mute",
        )
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, _| bail!("lost response"))
        .unwrap();
    assert_eq!(done.state, "failed");
    assert_eq!(done.result["retryable"], true);
    assert_eq!(flag(&core), baseline & !0x200);
    core.execute_group("one", &operation.id, |_, _| {
        panic!("uncertain mutations must not resubmit")
    })
    .unwrap();
    // A reply that arrived but can't be verified is kept for review, so
    // repair can still confirm it; only a reply that never came is retryable.
    let (operation, _) = core
        .admit_group(
            "one",
            GroupMutation::Mute {
                thread_id: "peer".into(),
                muted: true,
            },
            "unverified-mute",
        )
        .unwrap();
    let done = core
        .execute_group("one", &operation.id, |_, _| Ok(vec![0xff]))
        .unwrap();
    assert_eq!(done.state, "needs_review");
    assert_eq!(done.result["retryable"], false);
}
#[test]
fn ordinary_request_shapes_keep_linux_wrappers_and_separate_commands() {
    let (_temp, core) = fixture();
    let state = core.account_state("one").unwrap();
    let room = "synthetic@chatroom";
    let create = group_mutation_requests(
        &state,
        &GroupMutation::Create {
            members: vec!["peer".into(), "other".into()],
            name: None,
        },
        false,
    )
    .unwrap();
    let fields = p::decode(&create[0].body).unwrap();
    assert_eq!(create[0].cgi, 119);
    assert_eq!(p::scalar(&fields, 3).unwrap(), 2);
    assert_eq!(
        p::data(&p::decode(p::data(&fields, 2).unwrap()).unwrap(), 1).unwrap(),
        b""
    );
    let add = group_mutation_requests(
        &state,
        &GroupMutation::AddMembers {
            group_id: room.into(),
            members: vec!["peer".into()],
        },
        false,
    )
    .unwrap();
    let delete = group_mutation_requests(
        &state,
        &GroupMutation::RemoveMembers {
            group_id: room.into(),
            members: vec!["peer".into()],
        },
        false,
    )
    .unwrap();
    let a = p::decode(&add[0].body).unwrap();
    let d = p::decode(&delete[0].body).unwrap();
    assert_eq!(
        p::data(&p::decode(p::data(&a, 4).unwrap()).unwrap(), 1).unwrap(),
        room.as_bytes()
    );
    assert!(p::optional(&a, 5).unwrap().is_none());
    assert_eq!(p::data(&d, 4).unwrap(), room.as_bytes());
    assert_eq!(p::scalar(&d, 5).unwrap(), 0);
    let my = group_mutation_requests(
        &state,
        &GroupMutation::MyName {
            group_id: room.into(),
            display_name: "Display".into(),
        },
        false,
    )
    .unwrap();
    let outer = p::decode(&my[0].body).unwrap();
    assert_eq!(outer.len(), 1);
    let list = p::decode(p::data(&outer, 1).unwrap()).unwrap();
    assert_eq!(p::scalar(&list, 1).unwrap(), 1);
    let item = p::decode(p::data(&list, 2).unwrap()).unwrap();
    assert_eq!(p::scalar(&item, 1).unwrap(), 48);
    let raw = p::unbuffer(p::data(&item, 2).unwrap()).unwrap();
    let payload = p::decode(&raw).unwrap();
    assert_eq!(p::data(&payload, 1).unwrap(), room.as_bytes());
    assert_eq!(p::data(&payload, 2).unwrap(), state.own_username.as_bytes());
    assert_eq!(p::data(&payload, 3).unwrap(), b"Display");
    let unmute = group_mutation_requests(
        &state,
        &GroupMutation::Mute {
            thread_id: room.into(),
            muted: false,
        },
        true,
    )
    .unwrap();
    assert_eq!(
        unmute.iter().map(|r| r.opcode).collect::<Vec<_>>(),
        [Some(20), Some(74)]
    );
    let clear = group_mutation_requests(
        &state,
        &GroupMutation::ClearAnnouncement {
            group_id: room.into(),
        },
        false,
    )
    .unwrap();
    let f = p::decode(&clear[0].body).unwrap();
    assert_eq!(clear[0].cgi, 993);
    assert_eq!(p::data(&f, 3).unwrap(), b"");
    assert_eq!(p::data(&f, 5).unwrap(), b"");
    assert_eq!(p::scalar(&f, 8).unwrap(), 1);
    for n in [4, 6, 7] {
        assert!(p::optional(&f, n).unwrap().is_none());
    }
}
fn oplog(code: i32) -> Vec<u8> {
    p::message(&[
        p::int32(1, 0),
        p::bytes(
            2,
            &p::message(&[p::uint(1, 1), p::bytes(2, &p::varint(code as i64 as u64))]).unwrap(),
        ),
    ])
    .unwrap()
}
pub(crate) fn make_group(core: &Core) {
    let (op, _) = core.admit_group("one", create(), "setup").unwrap();
    let done = core
        .execute_group("one", &op.id, |_, _| Ok(created(false)))
        .unwrap();
    assert_eq!(done.state, "succeeded");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_network_wait_allows_readers_and_replay_does_not_resubmit() {
    struct PausedGroup {
        began: tokio::sync::Notify,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        calls: AtomicUsize,
    }
    impl crate::upstream::Upstream for PausedGroup {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn group_mutation_raw(&self, _: &mut AccountState, _: &GroupRpc) -> Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.began.notify_one();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))?;
            Ok(created(false))
        }
    }
    let (_temp, mut core) = fixture();
    let (release, wait) = std::sync::mpsc::channel();
    let host = Arc::new(PausedGroup {
        began: Default::default(),
        release: Mutex::new(wait),
        calls: AtomicUsize::new(0),
    });
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = host.clone();
    let operation = core
        .mutate_group("one", create(), "concurrent-create")
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), host.began.notified())
        .await
        .unwrap();
    let writer = tokio::time::timeout(std::time::Duration::from_secs(1), core.lock_account("one"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    drop(writer);
    release.send(()).unwrap();
    let replay = core
        .mutate_group("one", create(), "concurrent-create")
        .await
        .unwrap();
    assert_eq!(replay.id, operation.id);
    assert_eq!(replay.state, "succeeded");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn admission_guard_prevents_credential_updates_before_group_execution() {
    let (_temp, core) = fixture();
    let (operation, created_operation, guard) = core
        .admit_group_guarded("one", create(), "held-admission")
        .await
        .unwrap();
    assert!(created_operation);
    let changed = Arc::new(AtomicUsize::new(0));
    let other_core = core.clone();
    let other_changed = changed.clone();
    let (began, waiting) = tokio::sync::oneshot::channel();
    let update = tokio::spawn(async move {
        began.send(()).unwrap();
        let _guard = other_core.lock_account("one").await.unwrap();
        let state = other_core.account_state("one").unwrap();
        other_core.save_state("one", &state).unwrap();
        other_changed.store(1, Ordering::SeqCst);
    });
    waiting.await.unwrap();
    assert_eq!(changed.load(Ordering::SeqCst), 0);
    let completed = core
        .execute_group("one", &operation.id, |_, _| {
            assert_eq!(changed.load(Ordering::SeqCst), 0);
            Ok(created(false))
        })
        .unwrap();
    assert_eq!(completed.state, "succeeded");
    drop(guard);
    update.await.unwrap();
    assert_eq!(changed.load(Ordering::SeqCst), 1);
}
#[test]
fn a_retired_key_replayed_after_newer_history_never_reaches_the_service() {
    let (_temp, core) = fixture();
    let calls = AtomicUsize::new(0);
    let (old, created_old) = core.admit_group("one", create(), "old-key").unwrap();
    assert!(created_old);
    let done = core
        .execute_group("one", &old.id, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(created(false))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    // Newer history that has not run yet.
    let (newer, _) = core.admit_group("one", create(), "newer-key").unwrap();
    let later = chrono::Utc::now().timestamp() + 366 * 86_400;
    let mut after = 0;
    loop {
        let step = core.store.retention_step("one", later, after).unwrap();
        after = step.runtime_after;
        if !step.more {
            break;
        }
    }
    let replay = core.admit_group("one", create(), "old-key").unwrap_err();
    assert_eq!(replay.to_string(), "idempotency_key_expired");
    assert_eq!(
        core.store
            .operation("one", &old.id)
            .unwrap_err()
            .to_string(),
        "operation_expired"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let pending = core.store.group_mutation("one", &newer.id).unwrap();
    assert_eq!(pending.phase, "queued");
    assert!(!pending.encrypted_request.is_empty());
}
#[test]
fn partial_create_retains_identity_and_never_invents_an_omitted_success() {
    let (_temp, core) = fixture();
    let (op, yes) = core.admit_group("one", create(), "key").unwrap();
    assert!(yes);
    let calls = AtomicUsize::new(0);
    let done = core
        .execute_group("one", &op.id, |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(
                core.store.group_mutation("one", &op.id).unwrap().phase,
                "submitting"
            );
            Ok(created(false))
        })
        .unwrap();
    assert_eq!(done.state, "succeeded");
    assert_eq!(done.result["memberOutcome"], "partial");
    assert_eq!(done.result["groupId"], "synthetic@chatroom");
    assert_eq!(done.result["unconfirmedMembers"], json!(["other"]));
    assert_eq!(
        core.group_member("one", "synthetic@chatroom", "peer")
            .unwrap()["state"],
        "present"
    );
    assert_eq!(
        core.group_member("one", "synthetic@chatroom", "other")
            .unwrap()["state"],
        "unconfirmed"
    );
    let (same, new) = core.admit_group("one", create(), "key").unwrap();
    assert!(!new);
    assert_eq!(same.id, op.id);
    core.execute_group("one", &op.id, |_, _| panic!("must never resubmit"))
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(core
        .admit_group(
            "one",
            GroupMutation::Create {
                members: vec!["peer".into()],
                name: None
            },
            "key"
        )
        .is_err());
}
#[test]
fn lost_or_malformed_reply_stops_and_preserves_any_created_identity() {
    for malformed in [false, true] {
        let (_temp, core) = fixture();
        let (op, _) = core.admit_group("one", create(), "key").unwrap();
        let done = core
            .execute_group("one", &op.id, |_, _| {
                if malformed {
                    Ok(created(true))
                } else {
                    bail!("synthetic loss")
                }
            })
            .unwrap();
        assert_eq!(done.state, "needs_review");
        if malformed {
            assert_eq!(done.result["groupId"], "synthetic@chatroom");
        }
        core.execute_group("one", &op.id, |_, _| panic!("uncertain cannot retry"))
            .unwrap();
        assert!(core.cancel_operation("one", &op.id).is_err());
    }
}
#[test]
fn leave_keeps_known_cleanup_rejection_but_stops_at_an_uncertain_step() {
    for uncertain in [false, true] {
        let (_temp, core) = fixture();
        make_group(&core);
        let (op, _) = core
            .admit_group(
                "one",
                GroupMutation::Leave {
                    group_id: "synthetic@chatroom".into(),
                },
                "leave",
            )
            .unwrap();
        let mut calls = vec![];
        let done = core
            .execute_group("one", &op.id, |_, rpc| {
                calls.push(rpc.opcode.unwrap());
                Ok(oplog(if calls.len() == 1 {
                    -1
                } else if uncertain {
                    -433
                } else {
                    0
                }))
            })
            .unwrap();
        assert_eq!(
            calls,
            if uncertain {
                vec![4, 7]
            } else {
                vec![4, 7, 16]
            }
        );
        assert_eq!(
            done.state,
            if uncertain {
                "needs_review"
            } else {
                "succeeded"
            }
        );
        let own = core
            .group_member("one", "synthetic@chatroom", "synthetic_self")
            .unwrap();
        assert_eq!(
            own["state"],
            if uncertain { "present" } else { "unconfirmed" }
        );
        core.execute_group("one", &op.id, |_, _| panic!("no leave replay"))
            .unwrap();
    }
}
#[test]
fn cancelled_or_changed_authorization_never_calls_transport() {
    for cancel in [false, true] {
        let (_temp, core) = fixture();
        let (op, _) = core.admit_group("one", create(), "key").unwrap();
        if cancel {
            core.cancel_operation("one", &op.id).unwrap();
        } else {
            core.store
                .put_runtime("one", "logout-epoch", b"new-generation")
                .unwrap();
        }
        let done = core
            .execute_group("one", &op.id, |_, _| panic!("must not call"))
            .unwrap();
        assert!(matches!(
            done.state.as_str(),
            "cancelled" | "needs_review" | "failed"
        ));
    }
}
#[test]
fn interrupted_received_create_recovers_identity_without_network() {
    let (_temp, core) = fixture();
    let (op, _) = core.admit_group("one", create(), "key").unwrap();
    let cipher = core.store.runtime("one", "account-state").unwrap().unwrap();
    core.store
        .begin_group_step("one", &op.id, 0, &cipher, None, &core.ownership_generation)
        .unwrap();
    let receipts = Receipts {
        replies: vec![created(true)],
        ..Default::default()
    };
    core.store
        .receive_group_step(
            "one",
            &op.id,
            0,
            &core
                .vault
                .seal(
                    "one",
                    &purpose(&op.id, "receipts"),
                    &serde_json::to_vec(&receipts).unwrap(),
                )
                .unwrap(),
        )
        .unwrap();
    core.store.recover_group_mutations("one").unwrap();
    core.repair_group_mutations("one").unwrap();
    let done = core.store.operation("one", &op.id).unwrap();
    assert_eq!(done.state, "needs_review");
    assert_eq!(done.result["groupId"], "synthetic@chatroom");
    core.execute_group("one", &op.id, |_, _| panic!("recovery cannot send"))
        .unwrap();
}
#[test]
fn create_persists_member_pinyin_and_rename_clears_stale_group_pinyin() {
    let (_temp, core) = fixture();
    let member_with_pinyin = |id: &str, status: u32, nick: &str, init: &str, qp: &str| {
        p::message(&[
            p::bytes(1, &p::bytes(1, id.as_bytes())),
            p::uint(2, status.into()),
            p::bytes(3, &p::bytes(1, nick.as_bytes())),
            p::bytes(4, &p::bytes(1, init.as_bytes())),
            p::bytes(5, &p::bytes(1, qp.as_bytes())),
            p::int32(6, 0),
            p::bytes(9, &p::bytes(1, b"")),
            p::bytes(10, &p::bytes(1, b"")),
            p::bytes(11, &p::bytes(1, b"")),
            p::uint(12, 1),
        ])
        .unwrap()
    };
    let create_reply = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::bytes(2, &p::bytes(1, "项目组".as_bytes())),
        p::bytes(3, &p::bytes(1, b"XMZ")),
        p::bytes(4, &p::bytes(1, b"xiangmuzu")),
        p::uint(5, 2),
        p::bytes(6, &member_with_pinyin("peer", 0, "陈明", "CM", "chenming")),
        p::bytes(6, &member_with_pinyin("other", 0, "张伟", "ZW", "zhangwei")),
        p::bytes(7, &p::bytes(1, b"synthetic@chatroom")),
        p::bytes(8, &p::uint(1, 0)),
    ])
    .unwrap();
    let (op, _) = core.admit_group("one", create(), "create-pinyin").unwrap();
    let done = core
        .execute_group("one", &op.id, |_, _| Ok(create_reply.clone()))
        .unwrap();
    assert_eq!(done.state, "succeeded");
    let reader = core.profile_reader_owned("one").unwrap();
    let peer = reader.contact("peer").unwrap();
    assert_eq!(
        peer.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text("CM".into()))
    );
    assert_eq!(
        peer.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text("chenming".into()))
    );
    let group = reader.contact("synthetic@chatroom").unwrap();
    assert_eq!(
        group.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text("xiangmuzu".into()))
    );

    let (rename_op, _) = core
        .admit_group(
            "one",
            GroupMutation::Rename {
                group_id: "synthetic@chatroom".into(),
                name: "Alpha Room".into(),
            },
            "rename-clears-pinyin",
        )
        .unwrap();
    let renamed = core
        .execute_group("one", &rename_op.id, |_, _| Ok(oplog(0)))
        .unwrap();
    assert_eq!(renamed.state, "succeeded");
    let reader = core.profile_reader_owned("one").unwrap();
    let updated = reader.contact("synthetic@chatroom").unwrap();
    assert_eq!(updated.nickname.as_deref(), Some("Alpha Room"));
    assert_eq!(
        updated.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(
        updated.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text(String::new()))
    );
}
#[test]
fn add_members_clears_stale_pinyin_only_when_nickname_changes() {
    let (_temp, core) = fixture();
    make_group(&core);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-pinyin").unwrap();
    for (user, nick, init, qp) in [
        ("peer", "张伟", "ZW", "zhangwei"),
        ("other", "陈明", "CM", "chenming"),
    ] {
        let mut fields = RawFields::new();
        fields.insert("nick_name".into(), SqlValue::Text(nick.into()));
        fields.insert("pin_yin_initial".into(), SqlValue::Text(init.into()));
        fields.insert("quan_pin".into(), SqlValue::Text(qp.into()));
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &ContactProjection {
                username: user.into(),
                fields,
            },
            &options,
        )
        .unwrap();
    }
    let member_empty_pinyin = |id: &str, nick: &str| {
        p::message(&[
            p::bytes(1, &p::bytes(1, id.as_bytes())),
            p::uint(2, 0),
            p::bytes(3, &p::bytes(1, nick.as_bytes())),
            p::bytes(4, &p::bytes(1, b"")),
            p::bytes(5, &p::bytes(1, b"")),
            p::int32(6, 0),
            p::bytes(9, &p::bytes(1, b"")),
            p::bytes(10, &p::bytes(1, b"")),
            p::bytes(11, &p::bytes(1, b"")),
            p::uint(12, 1),
        ])
        .unwrap()
    };
    // CGI 120 reply: `peer` kept the same nickname (empty f4/f5 must keep saved pinyin);
    // `other` changed nickname to a symbol-only name (empty f4/f5 must clear stale pinyin).
    let add_reply = p::message(&[
        p::bytes(1, &p::int32(1, 0)),
        p::uint(2, 2),
        p::bytes(3, &member_empty_pinyin("peer", "张伟")),
        p::bytes(3, &member_empty_pinyin("other", "⭐")),
    ])
    .unwrap();
    let (op, _) = core
        .admit_group(
            "one",
            GroupMutation::AddMembers {
                group_id: "synthetic@chatroom".into(),
                members: vec!["peer".into(), "other".into()],
            },
            "add-pinyin-branches",
        )
        .unwrap();
    let done = core
        .execute_group("one", &op.id, |_, _| Ok(add_reply.clone()))
        .unwrap();
    assert_eq!(done.state, "succeeded");
    let reader = core.profile_reader_owned("one").unwrap();
    let peer = reader.contact("peer").unwrap();
    assert_eq!(
        peer.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text("zhangwei".into()))
    );
    assert_eq!(
        peer.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text("ZW".into()))
    );
    let other = reader.contact("other").unwrap();
    assert_eq!(other.nickname.as_deref(), Some("⭐"));
    assert_eq!(
        other.raw_fields.get("quan_pin"),
        Some(&SqlValue::Text(String::new()))
    );
    assert_eq!(
        other.raw_fields.get("pin_yin_initial"),
        Some(&SqlValue::Text(String::new()))
    );
}
