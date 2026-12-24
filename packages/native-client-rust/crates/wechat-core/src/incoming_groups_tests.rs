use super::*;
use wechat_protocol::wire::SyncCommand;
pub(super) const ROOM: &str = "synthetic@chatroom";
pub(super) fn contact(name: &str, signals: bool) -> Vec<u8> {
    let mut f = vec![
        p::bytes(1, &p::bytes(1, ROOM.as_bytes())),
        p::bytes(2, &p::bytes(1, name.as_bytes())),
        p::bytes(3, b""),
        p::bytes(4, b""),
        p::uint(5, 0),
        p::bytes(6, &p::uint(1, 0)),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 2),
        p::uint(9, 3),
        p::uint(17, 0),
        p::uint(85, 1),
    ];
    if signals {
        f.extend([p::uint(53, 7), p::bytes(57, &p::uint(1, 2)), p::uint(64, 3)]);
        // A non-remark control: remark-only controls queue a contact lookup
        // instead of holding the update (see `contact_remarks`).
        let control = p::message(&[
            p::uint(1, 1),
            p::uint(2, 14),
            p::uint(3, 1),
            p::bytes(4, &p::uint(1, 27)),
        ])
        .unwrap();
        f.push(p::bytes(
            89,
            &p::message(&[p::uint(1, 1), p::bytes(2, &control)]).unwrap(),
        ));
    }
    p::message(&f).unwrap()
}
fn staged(core: &Core) -> (String, Refresh) {
    let command = SyncCommand {
        id: 2,
        payload: contact("Phone title", true),
    };
    // Acknowledged at once; the group refresh runs in the background.
    core.apply_sync_command("one", &command, "phone-change", "live")
        .unwrap();
    assert!(core.store.runtime("one", "phone-change").unwrap().is_some());
    ready_refresh(core, "phone-change")
}
pub(super) fn ready_refresh(core: &Core, source: &str) -> (String, Refresh) {
    let (key, mut job) = core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .into_iter()
        .map(|(key, sealed)| {
            let job: Refresh =
                serde_json::from_slice(&core.vault.open_record("one", &key, &sealed).unwrap())
                    .unwrap();
            (key, job)
        })
        .find(|(_, job)| job.source == source)
        .unwrap();
    job.contact_revision = core.group_revision("one", ROOM).unwrap();
    job.contact_raw = Some(
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &contact("Fresh phone title", false)),
            p::bytes(4, &[0]),
        ])
        .unwrap(),
    );
    let changed = p::message(&[
        p::bytes(1, b"synthetic_self"),
        p::bytes(3, b"Phone display"),
        p::uint(6, 1),
        p::bytes(7, b"opaque"),
    ])
    .unwrap();
    job.roster_raw = Some(
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(3, 7),
            p::bytes(
                4,
                &p::message(&[p::uint(1, 1), p::bytes(2, &changed)]).unwrap(),
            ),
            p::bytes(5, b"peer"),
            p::uint(6, 2),
            p::bytes(7, &p::bytes(1, b"synthetic_self")),
            p::bytes(7, &p::bytes(1, b"peer")),
            p::uint(8, 1),
            p::bytes(9, &p::bytes(1, b"synthetic_self")),
        ])
        .unwrap(),
    );
    job.detail_raw = Some(
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(2, b"Phone announcement"),
            p::uint(3, 3),
            p::bytes(4, b"synthetic_self"),
            p::uint(5, 100),
            p::bytes(12, b"<announcement>Server XML</announcement>"),
        ])
        .unwrap(),
    );
    (key, job)
}
#[test]
fn incoming_changes_commit_before_events_and_owned_delta_refresh_keeps_unchanged_members() {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let (key, job) = staged(&core);
    let before = core.group_info("one", ROOM).unwrap();
    assert_eq!(before["name"], "Phone title");
    assert_eq!(before["muted"], true);
    assert_eq!(
        core.store
            .events("one", 0, 200)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "group.updated" && e.data["source"] == "remote_sync")
            .count(),
        1
    );
    core.save_incoming_group("one", &key, &job).unwrap();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 1);
    let updated = core.group_info("one", ROOM).unwrap();
    assert_eq!(updated["name"], "Fresh phone title");
    assert_eq!(updated["announcement"], "Phone announcement");
    assert_eq!(updated["myDisplayName"], "Phone display");
    assert_eq!(updated["ownerId"], "peer");
    assert_eq!(updated["administratorIds"], json!(["synthetic_self"]));
    assert_eq!(updated["canMentionAll"], true);
    assert_eq!(
        core.group_member("one", ROOM, "peer").unwrap()["state"],
        "present"
    );
    let newer = SyncCommand {
        id: 2,
        payload: contact("Later phone edit", false),
    };
    core.apply_sync_command("one", &newer, "newer-change", "live")
        .unwrap();
    let old = SyncCommand {
        id: 2,
        payload: contact("Phone title", true),
    };
    // Replaying the older update never overwrites the newer one.
    core.apply_sync_command("one", &old, "phone-change", "live")
        .unwrap();
    assert_eq!(
        core.group_info("one", ROOM).unwrap()["name"],
        "Later phone edit"
    );
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 0);
}
#[test]
fn a_refresh_superseded_once_refetches_once_and_leaves_the_queue() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Server {
        contact: Vec<u8>,
        roster: Vec<u8>,
        detail: Vec<u8>,
        calls: Arc<AtomicUsize>,
    }
    impl crate::upstream::Upstream for Server {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
            // The first refetch fails.
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                bail!("synthetic_network_error");
            }
            Ok(self.contact.clone())
        }
        fn lookup_room_raw(&self, _: &mut AccountState, _: &str, _: u32) -> Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.roster.clone())
        }
        fn group_detail_raw(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.detail.clone())
        }
    }
    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let (key, job) = staged(&core);
    let calls = Arc::new(AtomicUsize::new(0));
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(Server {
        contact: job.contact_raw.clone().unwrap(),
        roster: job.roster_raw.clone().unwrap(),
        detail: job.detail_raw.clone().unwrap(),
        calls: calls.clone(),
    });
    // The job already holds fetched bodies when another update to the same
    // group lands once, before the job applies them.
    core.save_incoming_group("one", &key, &job).unwrap();
    core.mark_group_revision("one", ROOM, "concurrent-update")
        .unwrap();
    // A copy an earlier release saved under the queue's names is not a job.
    let legacy = format!("{key}:superseded:1");
    core.store.put_runtime("one", &legacy, b"legacy").unwrap();

    // The superseded bodies are saved once; the refetch fails and backs off.
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let sealed = core.store.runtime("one", &key).unwrap().unwrap();
    let mut backed_off: Refresh =
        serde_json::from_slice(&core.vault.open_record("one", &key, &sealed).unwrap()).unwrap();
    assert!(backed_off.not_before > 0);
    // While backed off, another immediate pass makes no upstream call.
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    backed_off.not_before = 0;
    core.save_incoming_group("one", &key, &backed_off).unwrap();
    // The retry refetches without saving the same bodies again, then applies.
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(
        core.group_info("one", ROOM).unwrap()["name"],
        "Fresh phone title"
    );
    // Later ticks find nothing to do and never ask the server again.
    for _ in 0..3 {
        assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    let saved = core
        .store
        .runtime_prefix("one", "incoming-group-superseded:", 10)
        .unwrap();
    let keys: Vec<_> = saved.into_iter().map(|(key, _)| key).collect();
    assert_eq!(keys, [superseded(&key, 1)]);
    assert_eq!(
        core.store.runtime("one", &done("phone-change")).unwrap(),
        Some(b"phone-change".to_vec())
    );
}
#[test]
fn held_group_refresh_stores_source_receipt_and_keeps_bodies_under_receipt() {
    struct FailingServer;
    impl crate::upstream::Upstream for FailingServer {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, _: &[String]) -> Result<Vec<u8>> {
            bail!("synthetic_network_error")
        }
    }
    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let (key, _job) = staged(&core);
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(FailingServer);
    for attempt in 0..3 {
        if attempt > 0 {
            let mut retry = load_pending_job(&core, &key);
            retry.not_before = 0;
            core.save_incoming_group("one", &key, &retry).unwrap();
        }
        assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    }
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    let held_key = key.replace("pending:", "held:");
    let receipt_key = key.replace("pending:", "receipt:");
    assert_eq!(
        core.store.runtime("one", &held_key).unwrap(),
        Some(b"phone-change".to_vec())
    );
    assert!(core.store.runtime("one", &receipt_key).unwrap().is_some());
}
#[test]
fn local_repair_never_fetches_missing_data_or_overwrites_a_newer_change() {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let (key, mut job) = staged(&core);
    job.contact_raw = None;
    core.save_incoming_group("one", &key, &job).unwrap();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 0);
    let (_, job) = staged(&core);
    core.save_incoming_group("one", &key, &job).unwrap();
    core.mark_group_revision("one", ROOM, "newer").unwrap();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 0);
    assert_eq!(core.group_info("one", ROOM).unwrap()["name"], "Phone title");
    core.store
        .put_runtime("one", "logout-epoch", b"changed")
        .unwrap();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 0);
}

#[test]
#[expect(clippy::too_many_lines)]
fn incoming_group_refresh_clears_display_name_for_changed_members_and_keeps_unchanged_delta_members(
) {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "roster-clear-test").unwrap();

    let initial_raw = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(3, 7),
        p::bytes(
            4,
            &p::message(&[
                p::uint(1, 2),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"synthetic_self"),
                        p::bytes(2, b"Self Nick"),
                        p::bytes(3, b"Self Room Name"),
                        p::uint(6, 1),
                        p::bytes(7, b"inviter-self"),
                    ])
                    .unwrap(),
                ),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"peer"),
                        p::bytes(2, b"Peer Nick"),
                        p::bytes(3, b"Peer Room Name"),
                        p::uint(6, 2),
                        p::bytes(7, b"inviter-peer"),
                    ])
                    .unwrap(),
                ),
            ])
            .unwrap(),
        ),
        p::bytes(5, b"peer"),
        p::uint(6, 2),
        p::bytes(7, &p::bytes(1, b"synthetic_self")),
        p::bytes(7, &p::bytes(1, b"peer")),
    ])
    .unwrap();
    let initial_reply = MetadataReply {
        value: wechat_protocol::wire::decode_room(&initial_raw, ROOM).unwrap(),
        raw: initial_raw,
    };
    core.project_metadata_roster(&location, &keys, &initial_reply, &options, true)
        .unwrap();
    assert_eq!(
        core.group_member("one", ROOM, "synthetic_self").unwrap()["member"]["roomDisplayName"],
        "Self Room Name"
    );
    assert_eq!(
        core.group_member("one", ROOM, "peer").unwrap()["member"]["roomDisplayName"],
        "Peer Room Name"
    );

    // Delta CGI 551 reply: only `peer` changed and cleared its display name (field 3 omitted)
    // and opaque inviter (field 7 omitted). `synthetic_self` is omitted from f4 and kept via f7.
    // Also include an extra removed member in f4 absent from f7 to match official f7 filtering.
    let delta_clear_raw = p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(3, 8),
        p::bytes(
            4,
            &p::message(&[
                p::uint(1, 2),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"peer"),
                        p::bytes(2, b"Peer Nick"),
                        p::uint(6, 0),
                    ])
                    .unwrap(),
                ),
                p::bytes(
                    2,
                    &p::message(&[
                        p::bytes(1, b"removed_member"),
                        p::bytes(2, b"Removed"),
                        p::uint(6, 0),
                    ])
                    .unwrap(),
                ),
            ])
            .unwrap(),
        ),
        p::bytes(5, b"peer"),
        p::uint(6, 2),
        p::bytes(7, &p::bytes(1, b"synthetic_self")),
        p::bytes(7, &p::bytes(1, b"peer")),
    ])
    .unwrap();
    let delta_reply = MetadataReply {
        value: wechat_protocol::wire::decode_room(&delta_clear_raw, ROOM).unwrap(),
        raw: delta_clear_raw,
    };
    core.project_metadata_roster(&location, &keys, &delta_reply, &options, true)
        .unwrap();
    let peer_member = core.group_member("one", ROOM, "peer").unwrap();
    assert_eq!(peer_member["member"]["roomDisplayName"], Value::Null);
    assert_eq!(peer_member["member"]["displayName"], "Peer Nick");
    assert_eq!(peer_member["member"]["mentionName"], "Peer Nick");
    assert_eq!(
        core.group_member("one", ROOM, "synthetic_self").unwrap()["member"]["roomDisplayName"],
        "Self Room Name"
    );
    assert_eq!(
        core.group_member("one", ROOM, "removed_member").unwrap()["state"],
        "unconfirmed"
    );

    // Full incoming sync refresh clears `synthetic_self` too when wire field 3 is omitted.
    let (key, mut job) = staged(&core);
    job.roster_raw = Some(
        p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(3, 9),
            p::bytes(
                4,
                &p::message(&[
                    p::uint(1, 2),
                    p::bytes(
                        2,
                        &p::message(&[
                            p::bytes(1, b"synthetic_self"),
                            p::bytes(2, b"Self Nick"),
                            p::uint(6, 0),
                        ])
                        .unwrap(),
                    ),
                    p::bytes(
                        2,
                        &p::message(&[
                            p::bytes(1, b"peer"),
                            p::bytes(2, b"Peer Nick"),
                            p::uint(6, 0),
                        ])
                        .unwrap(),
                    ),
                ])
                .unwrap(),
            ),
            p::bytes(5, b"peer"),
            p::uint(6, 2),
            p::bytes(7, &p::bytes(1, b"synthetic_self")),
            p::bytes(7, &p::bytes(1, b"peer")),
        ])
        .unwrap(),
    );
    core.save_incoming_group("one", &key, &job).unwrap();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 1);
    assert_eq!(
        core.group_info("one", ROOM).unwrap()["myDisplayName"],
        Value::Null
    );
    let self_member = core.group_member("one", ROOM, "synthetic_self").unwrap();
    assert_eq!(self_member["member"]["roomDisplayName"], Value::Null);
    assert_eq!(self_member["member"]["displayName"], "Self Nick");
}

fn room_contact(room: &str, name: &str, signals: bool) -> Vec<u8> {
    let mut f = vec![
        p::bytes(1, &p::bytes(1, room.as_bytes())),
        p::bytes(2, &p::bytes(1, name.as_bytes())),
        p::bytes(3, b""),
        p::bytes(4, b""),
        p::uint(5, 0),
        p::bytes(6, &p::uint(1, 0)),
        p::uint(7, u64::from(u32::MAX)),
        p::uint(8, 2),
        p::uint(9, 3),
        p::uint(17, 0),
        p::uint(85, 1),
    ];
    if signals {
        f.extend([p::uint(53, 7), p::bytes(57, &p::uint(1, 2)), p::uint(64, 3)]);
    }
    p::message(&f).unwrap()
}

fn room_contact_reply(room: &str, name: &str) -> Vec<u8> {
    p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(2, 1),
        p::bytes(3, &room_contact(room, name, false)),
        p::bytes(4, &[0]),
    ])
    .unwrap()
}

fn room_roster_reply() -> Vec<u8> {
    let self_member = p::message(&[
        p::bytes(1, b"synthetic_self"),
        p::bytes(2, b"Self Nick"),
        p::bytes(3, b"Self Room Display"),
        p::uint(6, 1),
        p::bytes(7, b"opaque"),
    ])
    .unwrap();
    let peer_member = p::message(&[
        p::bytes(1, b"peer"),
        p::bytes(2, b"Peer Nick"),
        p::uint(6, 0),
    ])
    .unwrap();
    p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(3, 7),
        p::bytes(
            4,
            &p::message(&[
                p::uint(1, 2),
                p::bytes(2, &self_member),
                p::bytes(2, &peer_member),
            ])
            .unwrap(),
        ),
        p::bytes(5, b"peer"),
        p::uint(6, 2),
        p::bytes(7, &p::bytes(1, b"synthetic_self")),
        p::bytes(7, &p::bytes(1, b"peer")),
        p::uint(8, 1),
        p::bytes(9, &p::bytes(1, b"synthetic_self")),
    ])
    .unwrap()
}

fn room_detail_reply(announcement: &str) -> Vec<u8> {
    p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, announcement.as_bytes()),
        p::uint(3, 3),
        p::bytes(4, b"synthetic_self"),
        p::uint(5, 100),
        p::bytes(12, b"<announcement>Synthetic XML</announcement>"),
    ])
    .unwrap()
}

fn queue_room(core: &Core, room: &str, receipt: &str) -> String {
    let command = SyncCommand {
        id: 2,
        payload: room_contact(room, &format!("Initial {room}"), true),
    };
    core.apply_sync_command("one", &command, receipt, "live")
        .unwrap();
    key(receipt)
}

fn load_pending_job(core: &Core, job_key: &str) -> Refresh {
    let sealed = core.store.runtime("one", job_key).unwrap().unwrap();
    serde_json::from_slice(&core.vault.open_record("one", job_key, &sealed).unwrap()).unwrap()
}

fn waker_fired(waker: &tokio::sync::Notify) -> bool {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_millis(20), waker.notified())
                .await
                .is_ok()
        })
}

type RosterHook = Box<dyn Fn(&str) + Send + Sync>;

struct BatchServer {
    calls: Arc<std::sync::atomic::AtomicUsize>,
    looked_up: Arc<Mutex<Vec<String>>>,
    fail_room: Option<String>,
    on_roster: Option<RosterHook>,
}
impl crate::upstream::Upstream for BatchServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let room = &ids[0];
        self.looked_up.lock().unwrap().push(room.clone());
        if self.fail_room.as_deref() == Some(room.as_str()) {
            bail!("synthetic_network_error");
        }
        Ok(room_contact_reply(room, &format!("Fresh {room}")))
    }
    fn lookup_room_raw(&self, _: &mut AccountState, room: &str, _: u32) -> Result<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = &self.on_roster {
            hook(room);
        }
        Ok(room_roster_reply())
    }
    fn group_detail_raw(&self, _: &mut AccountState, room: &str) -> Result<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(room_detail_reply(&format!("Notice {room}")))
    }
}

#[test]
fn enqueue_wakes_account_and_batch_refreshes_up_to_limit_then_finishes_rest() {
    use std::sync::atomic::AtomicUsize;

    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let waker = core.account_waker("one");
    let calls = Arc::new(AtomicUsize::new(0));
    let looked_up = Arc::new(Mutex::new(Vec::new()));
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(BatchServer {
        calls: calls.clone(),
        looked_up: looked_up.clone(),
        fail_room: None,
        on_roster: None,
    });

    let total = GROUPS_PER_PASS + 2;
    let rooms: Vec<String> = (0..total)
        .map(|i| format!("synthetic-batch-{i}@chatroom"))
        .collect();
    // First enqueue wakes the account loop; re-enqueuing the same receipt does not.
    queue_room(&core, &rooms[0], "batch-receipt-0");
    assert!(waker_fired(&waker));
    let record =
        wechat_protocol::wire::decode_contact_record(&room_contact(&rooms[0], "Dup", true))
            .unwrap();
    assert!(core
        .queue_incoming_group("one", &record, "batch-receipt-0", "live")
        .unwrap());
    assert!(!waker_fired(&waker));

    for (index, room) in rooms.iter().enumerate().skip(1) {
        queue_room(&core, room, &format!("batch-receipt-{index}"));
    }
    // Drain the enqueue wake before testing pass-level wakes.
    assert!(waker_fired(&waker));
    assert_eq!(
        core.store.incoming_group_refreshes("one").unwrap().len(),
        total
    );

    // Pass 1 applies GROUPS_PER_PASS groups and wakes because due jobs remain.
    assert_eq!(
        core.refresh_incoming_groups("one", true).unwrap(),
        GROUPS_PER_PASS
    );
    assert_eq!(calls.load(Ordering::SeqCst), GROUPS_PER_PASS * 3);
    assert_eq!(
        core.store.incoming_group_refreshes("one").unwrap().len(),
        total - GROUPS_PER_PASS
    );
    assert!(waker_fired(&waker));

    // Pass 2 finishes the remaining groups and does not wake once drained.
    assert_eq!(
        core.refresh_incoming_groups("one", true).unwrap(),
        total - GROUPS_PER_PASS
    );
    assert_eq!(calls.load(Ordering::SeqCst), total * 3);
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    assert!(!waker_fired(&waker));

    for room in &rooms {
        let info = core.group_info("one", room).unwrap();
        assert_eq!(info["name"], format!("Fresh {room}"));
        assert_eq!(info["announcement"], format!("Notice {room}"));
        assert_eq!(
            core.group_member("one", room, "peer").unwrap()["state"],
            "present"
        );
    }
}

#[test]
fn network_error_stops_pass_backs_off_failing_group_and_holds_after_three_failures() {
    use std::sync::atomic::AtomicUsize;

    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let waker = core.account_waker("one");
    let calls = Arc::new(AtomicUsize::new(0));
    let looked_up = Arc::new(Mutex::new(Vec::new()));
    let failing = "synthetic-err-2@chatroom".to_owned();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(BatchServer {
        calls: calls.clone(),
        looked_up: looked_up.clone(),
        fail_room: Some(failing.clone()),
        on_roster: None,
    });

    let keys: Vec<String> = (0..5)
        .map(|i| {
            queue_room(
                &core,
                &format!("synthetic-err-{i}@chatroom"),
                &format!("err-{i}"),
            )
        })
        .collect();
    assert!(waker_fired(&waker));

    // Pass 1 applies groups 0 and 1, fails on group 2 and stops without touching 3 or 4.
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 2);
    assert_eq!(
        *looked_up.lock().unwrap(),
        vec![
            "synthetic-err-0@chatroom",
            "synthetic-err-1@chatroom",
            "synthetic-err-2@chatroom",
        ]
    );
    assert!(!waker_fired(&waker));
    let failed_once = load_pending_job(&core, &keys[2]);
    assert_eq!(failed_once.attempts, 1);
    assert!(failed_once.not_before > 0);
    assert_eq!(load_pending_job(&core, &keys[3]).attempts, 0);
    assert_eq!(load_pending_job(&core, &keys[4]).attempts, 0);

    // While group 2 is backed off, healthy groups 3 and 4 run without being blocked.
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 2);
    assert_eq!(core.store.incoming_group_refreshes("one").unwrap().len(), 1);
    assert!(!waker_fired(&waker));

    // Second failure keeps the job queued with a longer backoff and no held event yet.
    let mut retry2 = load_pending_job(&core, &keys[2]);
    let first_backoff = retry2.not_before;
    retry2.not_before = 0;
    core.save_incoming_group("one", &keys[2], &retry2).unwrap();
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    let failed_twice = load_pending_job(&core, &keys[2]);
    assert_eq!(failed_twice.attempts, 2);
    assert!(failed_twice.not_before >= first_backoff + RETRY_BACKOFF_BASE_SECONDS);
    assert!(!waker_fired(&waker));
    assert!(!core
        .store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|event| event.kind == "group.refresh_blocked"));

    // Third failure moves the job to held: and emits group.refresh_blocked.
    let mut retry3 = failed_twice;
    retry3.not_before = 0;
    core.save_incoming_group("one", &keys[2], &retry3).unwrap();
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 0);
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    assert!(core
        .store
        .runtime("one", &keys[2].replace("pending:", "held:"))
        .unwrap()
        .is_some());
    let held_events: Vec<_> = core
        .store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "group.refresh_blocked")
        .collect();
    assert_eq!(held_events.len(), 1);
    assert_eq!(held_events[0].data["groupId"], failing);
    assert!(!waker_fired(&waker));
}

#[test]
fn supersede_handling_works_partway_through_a_batch() {
    use std::sync::atomic::AtomicUsize;

    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let calls = Arc::new(AtomicUsize::new(0));
    let looked_up = Arc::new(Mutex::new(Vec::new()));
    let core_slot: Arc<Mutex<Option<std::sync::Weak<Core>>>> = Arc::new(Mutex::new(None));
    let core_for_hook = core_slot.clone();
    let bumped = Arc::new(AtomicBool::new(false));
    let bumped_hook = bumped.clone();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(BatchServer {
        calls: calls.clone(),
        looked_up: looked_up.clone(),
        fail_room: None,
        on_roster: Some(Box::new(move |room| {
            if room == "synthetic-sup-4@chatroom" && !bumped_hook.swap(true, Ordering::SeqCst) {
                if let Some(core) = core_for_hook
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade)
                {
                    core.mark_group_revision("one", room, "concurrent-mid-fetch")
                        .unwrap();
                }
            }
        })),
    });
    *core_slot.lock().unwrap() = Some(Arc::downgrade(&core));

    // Part A: pre-superseded job partway through a batch archives once and refetches cleanly.
    let _k0 = queue_room(&core, "synthetic-sup-0@chatroom", "sup-0");
    let k1 = queue_room(&core, "synthetic-sup-1@chatroom", "sup-1");
    let _k2 = queue_room(&core, "synthetic-sup-2@chatroom", "sup-2");
    let mut stale = load_pending_job(&core, &k1);
    stale.contact_revision = core
        .group_revision("one", "synthetic-sup-1@chatroom")
        .unwrap();
    stale.contact_raw = Some(room_contact_reply(
        "synthetic-sup-1@chatroom",
        "Stale title",
    ));
    stale.roster_raw = Some(room_roster_reply());
    stale.detail_raw = Some(room_detail_reply("Stale notice"));
    core.save_incoming_group("one", &k1, &stale).unwrap();
    core.mark_group_revision("one", "synthetic-sup-1@chatroom", "concurrent-before")
        .unwrap();

    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 3);
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    assert_eq!(
        core.group_info("one", "synthetic-sup-1@chatroom").unwrap()["name"],
        "Fresh synthetic-sup-1@chatroom"
    );
    let saved: Vec<_> = core
        .store
        .runtime_prefix("one", "incoming-group-superseded:", 10)
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(saved, [superseded(&k1, 1)]);

    // Part B: mid-fetch supersede on group 4 does not block groups 3 and 5,
    // keeps group 4 queued without overwriting, and refetches on the next pass.
    let _k3 = queue_room(&core, "synthetic-sup-3@chatroom", "sup-3");
    let k4 = queue_room(&core, "synthetic-sup-4@chatroom", "sup-4");
    let _k5 = queue_room(&core, "synthetic-sup-5@chatroom", "sup-5");
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 2);
    assert_eq!(core.store.incoming_group_refreshes("one").unwrap().len(), 1);
    assert_eq!(
        core.group_info("one", "synthetic-sup-4@chatroom").unwrap()["name"],
        "Initial synthetic-sup-4@chatroom"
    );
    assert_eq!(core.refresh_incoming_groups("one", true).unwrap(), 1);
    assert!(core
        .store
        .incoming_group_refreshes("one")
        .unwrap()
        .is_empty());
    assert_eq!(
        core.group_info("one", "synthetic-sup-4@chatroom").unwrap()["name"],
        "Fresh synthetic-sup-4@chatroom"
    );
    let saved: Vec<_> = core
        .store
        .runtime_prefix("one", "incoming-group-superseded:", 10)
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert!(saved.contains(&superseded(&k4, 2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_with_permit_releases_account_lock_during_fetch_and_aborts_on_disconnect() {
    let (began_tx, began_rx) = tokio::sync::oneshot::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    struct BlockingServer {
        began: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        resume: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl crate::upstream::Upstream for BlockingServer {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            Ok(room_contact_reply(&ids[0], "Blocked title"))
        }
        fn lookup_room_raw(&self, _: &mut AccountState, _: &str, _: u32) -> Result<Vec<u8>> {
            if let Some(tx) = self.began.lock().unwrap().take() {
                let _ = tx.send(());
            }
            self.resume
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Ok(room_roster_reply())
        }
        fn group_detail_raw(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
            Ok(room_detail_reply("Blocked notice"))
        }
    }

    let (_temp, mut core) = super::super::groups::tests::fixture();
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(BlockingServer {
        began: Mutex::new(Some(began_tx)),
        resume: Mutex::new(resume_rx),
    });
    let job_key = queue_room(&core, "synthetic-lock@chatroom", "lock-0");
    let guard = core.lock_account("one").await.unwrap();
    let fence = core.session_fence("one").unwrap();
    let worker = core.clone();
    let task = tokio::task::spawn_blocking(move || {
        let mut permit = crate::account_network::AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        worker.refresh_incoming_groups_with_permit(
            "one",
            true,
            Some(&mut permit),
            Some(&fence),
            Some(b"connected"),
        )
    });

    began_rx.await.unwrap();
    // Account lock must be released during blocking metadata RPCs.
    let concurrent_guard =
        tokio::time::timeout(std::time::Duration::from_secs(1), core.lock_account("one"))
            .await
            .unwrap()
            .unwrap();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    drop(concurrent_guard);

    resume_tx.send(()).unwrap();
    assert!(task.await.unwrap().is_err());
    // Disconnecting mid-fetch must not hold the job or burn its retry budget.
    let remaining = load_pending_job(&core, &job_key);
    assert_eq!(remaining.attempts, 0);
    assert!(core
        .store
        .runtime("one", &job_key.replace("pending:", "held:"))
        .unwrap()
        .is_none());
}

#[test]
fn retry_delay_tracks_earliest_backed_off_current_epoch_job() {
    let (_temp, core) = super::super::groups::tests::fixture();
    assert_eq!(
        core.next_incoming_group_retry_delay("one", 5).unwrap(),
        None
    );

    // Ready jobs (not_before <= now) do not shorten the normal tick interval.
    let k0 = queue_room(&core, "synthetic-delay-0@chatroom", "delay-0");
    assert_eq!(
        core.next_incoming_group_retry_delay("one", 5).unwrap(),
        None
    );

    // Backed-off jobs clamp to [1, max_seconds].
    let now = chrono::Utc::now().timestamp();
    let mut far = load_pending_job(&core, &k0);
    far.not_before = now + 20;
    core.save_incoming_group("one", &k0, &far).unwrap();
    assert_eq!(
        core.next_incoming_group_retry_delay("one", 5).unwrap(),
        Some(5)
    );

    let k1 = queue_room(&core, "synthetic-delay-1@chatroom", "delay-1");
    let mut soon = load_pending_job(&core, &k1);
    soon.not_before = now + 2;
    core.save_incoming_group("one", &k1, &soon).unwrap();
    let delay = core
        .next_incoming_group_retry_delay("one", 5)
        .unwrap()
        .unwrap();
    assert!((1..=2).contains(&delay), "unexpected delay: {delay}");

    // Old-epoch backed-off jobs are ignored.
    core.store
        .put_runtime("one", "logout-epoch", b"later-epoch")
        .unwrap();
    assert_eq!(
        core.next_incoming_group_retry_delay("one", 5).unwrap(),
        None
    );
}

#[test]
fn auth_rejected_propagates_without_holding_and_current_epoch_runs_before_old_epoch() {
    struct RejectAfterFirst {
        reject_room: String,
    }
    impl crate::upstream::Upstream for RejectAfterFirst {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
            if ids[0] == self.reject_room {
                return Err(wechat_protocol::ServiceRejected::new(
                    wechat_protocol::Service::Contact,
                    wechat_protocol::ServiceRejected::SESSION_REJECTED,
                )
                .into());
            }
            Ok(room_contact_reply(&ids[0], &format!("Fresh {}", ids[0])))
        }
        fn lookup_room_raw(&self, _: &mut AccountState, _: &str, _: u32) -> Result<Vec<u8>> {
            Ok(room_roster_reply())
        }
        fn group_detail_raw(&self, _: &mut AccountState, room: &str) -> Result<Vec<u8>> {
            Ok(room_detail_reply(&format!("Notice {room}")))
        }
    }

    let (_temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let rejected_room = "synthetic-reject@chatroom";
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = Arc::new(RejectAfterFirst {
        reject_room: rejected_room.into(),
    });

    // Queue an old-epoch job first (lower rowid), rotate logout-epoch, then
    // queue a healthy current-epoch job and one that triggers -13 rejection.
    let old_key = queue_room(&core, "synthetic-old-epoch@chatroom", "old-epoch-0");
    core.store
        .put_runtime("one", "logout-epoch", b"current-epoch")
        .unwrap();
    let healthy_room = "synthetic-current-ok@chatroom";
    let _healthy_key = queue_room(&core, healthy_room, "current-ok");
    let reject_key = queue_room(&core, rejected_room, "current-reject");

    // Current-epoch healthy job runs before the older-rowid old-epoch job;
    // then -13 propagates without burning attempts or moving the job to held:.
    let err = core.refresh_incoming_groups("one", true).unwrap_err();
    assert!(wechat_protocol::is_session_rejected(&err));
    assert_eq!(
        core.group_info("one", healthy_room).unwrap()["name"],
        format!("Fresh {healthy_room}")
    );
    assert_eq!(load_pending_job(&core, &reject_key).attempts, 0);
    assert_eq!(load_pending_job(&core, &old_key).attempts, 0);
    assert!(core
        .store
        .runtime("one", &reject_key.replace("pending:", "held:"))
        .unwrap()
        .is_none());
    assert!(!core
        .store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|event| event.kind == "group.refresh_blocked"));
}

#[test]
fn sealed_group_receipt_uses_base64_while_pending_stays_4_4_0_compatible() {
    let (_temp, core) = super::super::groups::tests::fixture();
    let sample_bytes: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
    let job = Refresh {
        group: ROOM.into(),
        source: "projected:b1:0".into(),
        origin: "live".into(),
        members: true,
        detail: true,
        member_version: 2,
        detail_version: 3,
        epoch: Some(b"epoch-1".to_vec()),
        attempts: 1,
        contact_raw: Some(sample_bytes.clone()),
        roster_raw: Some(sample_bytes.clone()),
        detail_raw: Some(sample_bytes.clone()),
        contact_revision: Some(b"rev-1".to_vec()),
        not_before: 0,
    };
    // Pending job keeps JSON byte arrays so a downgrade to 4.4.0 can still deserialize it.
    let pending_json = serde_json::to_value(&job).unwrap();
    assert!(pending_json["contact_raw"].is_array());
    // Sealed receipt serializes raw bytes as compact base64 (~60% smaller) and still round-trips.
    let receipt_key =
        "incoming-group-receipt:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let sealed = sealed_receipt(&core, "one", receipt_key, &job).unwrap();
    let opened = core.vault.open_record("one", receipt_key, &sealed).unwrap();
    let receipt_json: serde_json::Value = serde_json::from_slice(&opened).unwrap();
    assert!(receipt_json["contact_raw"].is_string());
    assert!(receipt_json["roster_raw"].is_string());
    assert!(opened.len() * 2 < serde_json::to_vec(&job).unwrap().len());
    // Refresh deserializes both compact base64 receipts and legacy byte-array records.
    let from_base64: Refresh = serde_json::from_slice(&opened).unwrap();
    assert_eq!(from_base64.contact_raw, job.contact_raw);
    assert_eq!(from_base64.roster_raw, job.roster_raw);
    let from_legacy: Refresh = serde_json::from_value(pending_json).unwrap();
    assert_eq!(from_legacy.contact_raw, job.contact_raw);
}

/// A versioned member reply for a group of the account and "peer". `row` is
/// peer's changed row, with these flags, and `administrators` the list WeChat
/// sends when it replaces the saved one.
fn administrators_after(core: &Core, version: u64, row: Option<u64>, list: &[&str]) -> Value {
    administrators_with(core, version, &["synthetic_self", "peer"], row, list)
}

fn administrators_with(
    core: &Core,
    version: u64,
    members: &[&str],
    row: Option<u64>,
    list: &[&str],
) -> Value {
    let row = row.map(|flags| p::message(&[p::bytes(1, b"peer"), p::uint(6, flags)]).unwrap());
    let rows: Vec<_> = std::iter::once(p::uint(1, u64::from(row.is_some())))
        .chain(row.iter().map(|row| p::bytes(2, row)))
        .collect();
    let mut reply = vec![
        p::bytes(1, &p::uint(1, 0)),
        p::uint(3, version),
        p::bytes(4, &p::message(&rows).unwrap()),
        p::bytes(5, b"synthetic_self"),
        p::uint(6, members.len() as u64),
    ];
    let ids = |field, ids: &[&str]| -> Vec<_> {
        ids.iter()
            .map(|id| p::bytes(field, &p::bytes(1, id.as_bytes())))
            .collect()
    };
    reply.extend(ids(7, members));
    if !list.is_empty() {
        reply.push(p::uint(8, 1));
        reply.extend(ids(9, list));
    }
    let raw = p::message(&reply).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "administrators").unwrap();
    let value = wechat_protocol::wire::decode_room(&raw, ROOM).unwrap();
    let reply = MetadataReply { value, raw };
    core.project_metadata_roster(&location, &keys, &reply, &options, true)
        .unwrap();
    core.group_info("one", ROOM).unwrap()["administratorIds"].clone()
}

#[test]
fn removing_the_last_administrator_clears_the_saved_list() {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let peer = json!(["peer"]);
    assert_eq!(administrators_after(&core, 7, Some(0x801), &["peer"]), peer);
    // Replies that say nothing about peer's role keep it.
    assert_eq!(administrators_after(&core, 8, None, &[]), peer);
    assert_eq!(administrators_after(&core, 9, Some(0x801), &[]), peer);
    // WeChat sends no list for a group without administrators. Only the flag
    // in the member's row is gone.
    assert_eq!(administrators_after(&core, 10, Some(1), &[]), json!([]));
    // The list itself still decides when WeChat sends it.
    assert_eq!(administrators_after(&core, 11, Some(1), &["peer"]), peer);
    // An administrator who left goes too.
    let left = administrators_with(&core, 12, &["synthetic_self"], None, &[]);
    assert_eq!(left, json!([]));
}

/// {1: {1: -13}}: WeChat ended the session.
const SESSION_ENDED: [u8; 13] = [
    0x0a, 0x0b, 0x08, 0xf3, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
];

#[derive(Clone, Copy, PartialEq)]
enum Read {
    Contact,
    Roster,
    Detail,
}

/// Says once that the session ended, in the reply to one kind of request. Until
/// the session is renewed, later requests fail without a reply.
struct EndsSession {
    ends_in: Mutex<Option<Read>>,
    /// Requests of this kind always fail without a reply.
    fails_in: Mutex<Option<Read>>,
    ended: AtomicBool,
    renewals: std::sync::atomic::AtomicUsize,
}

impl EndsSession {
    fn answer(&self, read: Read, reply: Vec<u8>) -> Result<Vec<u8>> {
        let fails = *self.fails_in.lock().unwrap() == Some(read);
        ensure!(!fails && !self.ended.load(Ordering::SeqCst), "no reply");
        if self
            .ends_in
            .lock()
            .unwrap()
            .take_if(|r| *r == read)
            .is_some()
        {
            self.ended.store(true, Ordering::SeqCst);
            return Ok(SESSION_ENDED.to_vec());
        }
        Ok(reply)
    }
}

impl crate::upstream::Upstream for EndsSession {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
        self.answer(Read::Contact, room_contact_reply(&ids[0], "Fresh name"))
    }
    fn lookup_room_raw(&self, _: &mut AccountState, _: &str, _: u32) -> Result<Vec<u8>> {
        self.answer(Read::Roster, room_roster_reply())
    }
    fn lookup_room_receipt(
        &self,
        state: &mut AccountState,
        room: &str,
        version: u32,
    ) -> Result<wechat_protocol::MetadataReply<wechat_protocol::RoomRoster>> {
        let raw = self.lookup_room_raw(state, room, version)?;
        let value = wechat_protocol::wire::decode_room(&raw, room)?;
        Ok(wechat_protocol::MetadataReply { value, raw })
    }
    fn group_detail_raw(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
        self.answer(Read::Detail, room_detail_reply("Fresh notice"))
    }
    fn renew_session(&self, state: &AccountState, _: &str) -> Result<AccountState> {
        self.renewals.fetch_add(1, Ordering::SeqCst);
        self.ended.store(false, Ordering::SeqCst);
        Ok(state.clone())
    }
}

fn session_ending(ends_in: Read) -> (tempfile::TempDir, Arc<Core>, Arc<EndsSession>) {
    let (temp, mut core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    let server = Arc::new(EndsSession {
        ends_in: Mutex::new(Some(ends_in)),
        fails_in: Mutex::new(None),
        ended: AtomicBool::new(false),
        renewals: Default::default(),
    });
    Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
        .unwrap()
        .upstream = server.clone();
    (temp, core, server)
}

#[test]
fn a_reply_that_ended_the_session_is_fetched_again_after_the_renewal() {
    use crate::upstream::Upstream;
    for ends_in in [Read::Contact, Read::Roster, Read::Detail] {
        let (_temp, core, server) = session_ending(ends_in);
        let job = queue_room(&core, ROOM, "ended-session");
        // The caller renews the session on this error, then tries again.
        let error = core.refresh_incoming_groups("one", true).unwrap_err();
        assert!(wechat_protocol::is_session_rejected(&error));
        assert_eq!(load_pending_job(&core, &job).attempts, 0);
        let state = core.account_state("one").unwrap();
        server.renew_session(&state, "").unwrap();
        core.refresh_incoming_groups("one", true).unwrap();
        assert_eq!(core.group_info("one", ROOM).unwrap()["name"], "Fresh name");
        assert!(core.store.runtime("one", &job).unwrap().is_none());
    }
}

/// Run one refresh to its end and return its result.
async fn refreshed(core: &Arc<Core>, action: crate::MetadataAction) -> Value {
    let started = core.start_metadata("one", action).unwrap();
    let finished = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let operation = core.store.operation("one", &started.id).unwrap();
            if matches!(operation.state.as_str(), "succeeded" | "failed") {
                break operation;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(finished.state, "succeeded", "{}", finished.result);
    finished.result
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_refresh_renews_an_ended_session_once() {
    let (_temp, core, server) = session_ending(Read::Roster);
    let action = crate::MetadataAction::Members {
        group_id: ROOM.into(),
        version: 0,
    };
    refreshed(&core, action).await;
    assert_eq!(server.renewals.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_refresh_renews_an_ended_session_once() {
    for ends_in in [Read::Contact, Read::Detail, Read::Roster] {
        let (_temp, core, server) = session_ending(ends_in);
        let action = crate::MetadataAction::Group {
            group_id: ROOM.into(),
        };
        let result = refreshed(&core, action).await;
        assert_eq!(server.renewals.load(Ordering::SeqCst), 1);
        assert_eq!(result["membersRefreshed"], json!(true));
        assert_eq!(result["failedItems"], json!(0));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_refresh_corrects_the_saved_administrators() {
    let (_temp, core, server) = session_ending(Read::Roster);
    server.ends_in.lock().unwrap().take();
    let saved = administrators_after(&core, 6, Some(0x801), &["peer"]);
    assert_eq!(saved, json!(["peer"]));
    let refresh = || crate::MetadataAction::Group {
        group_id: ROOM.into(),
    };
    // Without the member list, the rest is saved and the result says so.
    *server.fails_in.lock().unwrap() = Some(Read::Roster);
    let result = refreshed(&core, refresh()).await;
    assert_eq!(result["membersRefreshed"], json!(false));
    assert_eq!(result["failedItems"], json!(1));
    let group = core.group_info("one", ROOM).unwrap();
    assert_eq!(group["name"], "Fresh name");
    assert_eq!(group["administratorIds"], json!(["peer"]));

    // The reply names synthetic_self as the only administrator.
    server.fails_in.lock().unwrap().take();
    let result = refreshed(&core, refresh()).await;
    assert_eq!(result["membersRefreshed"], json!(true));
    assert_eq!(result["failedItems"], json!(0));
    let group = core.group_info("one", ROOM).unwrap();
    assert_eq!(group["administratorIds"], json!(["synthetic_self"]));
}
