//! Core tests for local Moments notice mark-read (outbound StatusNotify
//! opcode 7) and incoming cross-device sync projection (AddMsg type 51
//! opcode 7 `MomentsUnreadMsgStatus`).
use crate::moments_notices::MomentNoticeQuery;
use crate::moments_sync::tests::{fixture, login_state, MomentsLab, OWN};
use crate::moments_types::{MomentNoticeReadSyncState, MomentNoticesRead};
use crate::{Core, MomentNoticeReadEvent, MomentNoticeReadOrigin};
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use wechat_error::codes;
use wechat_profile::{
    MomentActionGroupInput, MomentActionInput, MomentSyncWrite, MOMENT_ACTION_COMMENT,
    MOMENT_ACTION_LIKE,
};
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;
use wechat_protocol::{AccountState, MomentNoticesReadNotification, SessionReadReply};
use wechat_store::{EventKind, Store};

#[derive(Default)]
struct ReadSyncUpstream {
    sent: Mutex<Vec<MomentNoticesReadNotification>>,
    replies: Mutex<VecDeque<Result<SessionReadReply>>>,
}

impl ReadSyncUpstream {
    fn push_reply(&self, reply: Result<SessionReadReply>) {
        self.replies.lock().unwrap().push_back(reply);
    }
    fn sent(&self) -> Vec<MomentNoticesReadNotification> {
        self.sent.lock().unwrap().clone()
    }
}

impl crate::upstream::Upstream for ReadSyncUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn notify_moment_notices_read(
        &self,
        _state: &mut AccountState,
        notification: &MomentNoticesReadNotification,
    ) -> Result<SessionReadReply> {
        self.sent.lock().unwrap().push(notification.clone());
        match self.replies.lock().unwrap().pop_front() {
            Some(reply) => reply,
            None => Ok(SessionReadReply {
                service_code: 0,
                accepted: true,
            }),
        }
    }
}

fn core_with_upstream(upstream: Arc<ReadSyncUpstream>) -> (tempfile::TempDir, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temp, core)
}

fn seed_notices(core: &Core, times: &[u32]) {
    core.ensure_moments_database("one", &login_state()).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-notices").unwrap();
    let writes: Vec<_> = times
        .iter()
        .enumerate()
        .map(|(i, &time)| {
            let mut staged = wechat_profile::stage_moment_notice(
                &MomentActionGroupInput {
                    id: (1u64 << 63) + 1 + i as u64,
                    client_id: format!("notice-{i}-{time}"),
                    current: MomentActionInput {
                        from_username: "wxid_friend".into(),
                        to_username: OWN.into(),
                        from_nickname: "Friend".into(),
                        kind: if i % 2 == 0 {
                            MOMENT_ACTION_LIKE
                        } else {
                            MOMENT_ACTION_COMMENT
                        },
                        create_time: time,
                        content: format!("c{i}"),
                        comment_id: (i + 1) as i32,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                OWN,
            );
            staged.create_time = time;
            MomentSyncWrite::Notice(staged)
        })
        .collect();
    wechat_profile::apply_moments_sync(&location, &keys, &writes, &options).unwrap();
}

fn read_events(core: &Core) -> Vec<MomentNoticeReadEvent> {
    core.store
        .events("one", 0, 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::MomentNoticeRead.as_str())
        .map(|event| serde_json::from_value(event.data).unwrap())
        .collect()
}

fn status_notify_command(from: &str, to: &str, xml: &str) -> SyncCommand {
    let payload = p::message(&[
        p::uint(1, 1),
        p::bytes(2, &p::bytes(1, from.as_bytes())),
        p::bytes(3, &p::bytes(1, to.as_bytes())),
        p::uint(4, 51),
        p::bytes(5, &p::bytes(1, xml.as_bytes())),
        p::uint(6, 3),
        p::uint(7, 1),
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, 1_790_000_999),
    ])
    .unwrap();
    SyncCommand { id: 5, payload }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mark_read_updates_sns_db_notifies_opcode_7_emits_event_and_is_idempotent() {
    let upstream = Arc::new(ReadSyncUpstream::default());
    let (_temp, core) = core_with_upstream(upstream.clone());
    let (location, _) = core.profile_location_keys("one").unwrap();
    let sns_db = location.root().join("db_storage/sns/sns.db");
    if sns_db.exists() {
        std::fs::remove_file(&sns_db).unwrap();
    }

    // Absent sns.db: no-op, no outbound StatusNotify, no event, does not create sns.db.
    let empty = core.mark_moment_notices_read("one").await.unwrap();
    assert_eq!(
        empty,
        MomentNoticesRead {
            updated: 0,
            up_to: None,
            remote_sync: MomentNoticeReadSyncState::NotNeeded,
            service_code: None,
        }
    );
    assert!(!sns_db.exists());
    assert!(upstream.sent().is_empty());
    assert!(read_events(&core).is_empty());

    // Seed three unread notices at times 100, 200, 300.
    seed_notices(&core, &[100, 200, 300]);
    let first = core.mark_moment_notices_read("one").await.unwrap();
    assert_eq!(
        first,
        MomentNoticesRead {
            updated: 3,
            up_to: Some(300),
            remote_sync: MomentNoticeReadSyncState::Accepted,
            service_code: Some(0),
        }
    );
    assert_eq!(
        upstream.sent(),
        [MomentNoticesReadNotification {
            max_create_time: 300,
            client_message_id: "MomentsUnreadMsgStatus:300".into(),
        }]
    );
    assert_eq!(
        read_events(&core),
        [MomentNoticeReadEvent {
            origin: MomentNoticeReadOrigin::Local,
            up_to: Some(300),
            updated: 3,
        }]
    );
    let unread = core
        .moment_notices("one", MomentNoticeQuery::new(None, Some(10), true).unwrap())
        .await
        .unwrap();
    assert!(unread.items.is_empty());

    // Idempotent repeat: 0 rows updated, still sends cutoff 300, no duplicate event.
    let repeat = core.mark_moment_notices_read("one").await.unwrap();
    assert_eq!(
        repeat,
        MomentNoticesRead {
            updated: 0,
            up_to: Some(300),
            remote_sync: MomentNoticeReadSyncState::Accepted,
            service_code: Some(0),
        }
    );
    assert_eq!(upstream.sent().len(), 2);
    assert_eq!(read_events(&core).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_mark_read_preserves_local_commit_when_outbound_notify_rejects_or_fails() {
    let upstream = Arc::new(ReadSyncUpstream::default());
    let (_temp, core) = core_with_upstream(upstream.clone());
    seed_notices(&core, &[100, 200]);

    upstream.push_reply(Ok(SessionReadReply {
        service_code: -13,
        accepted: false,
    }));
    let rejected = core.mark_moment_notices_read("one").await.unwrap();
    assert_eq!(
        rejected,
        MomentNoticesRead {
            updated: 2,
            up_to: Some(200),
            remote_sync: MomentNoticeReadSyncState::Rejected,
            service_code: Some(-13),
        }
    );
    assert_eq!(read_events(&core).len(), 1);
    assert!(core
        .moment_notices("one", MomentNoticeQuery::new(None, Some(10), true).unwrap())
        .await
        .unwrap()
        .items
        .is_empty());

    // Transport failure on a later retry still reports local state cleanly.
    upstream.push_reply(Err(anyhow::anyhow!("network reset")));
    let failed = core.mark_moment_notices_read("one").await.unwrap();
    assert_eq!(
        failed,
        MomentNoticesRead {
            updated: 0,
            up_to: Some(200),
            remote_sync: MomentNoticeReadSyncState::Failed,
            service_code: None,
        }
    );

    // Signed-out account fails with auth_required before touching the profile.
    core.store.put_runtime("one", "logged-out", b"1").unwrap();
    let err = core.mark_moment_notices_read("one").await.unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&err), "unexpected error: {err:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incoming_opcode_7_applies_cutoff_clears_all_on_zero_and_deduplicates_replay() {
    let lab = Arc::new(MomentsLab::default());
    let (_temp, core) = fixture(lab);
    seed_notices(&core, &[100, 200, 300]);

    // Partial cutoff at 200: marks 100 and 200 read, leaves 300 unread.
    let partial_xml =
        r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>200</arg></op></msg>"#;
    let partial_cmd = status_notify_command(OWN, OWN, partial_xml);
    core.apply_sync_command("one", &partial_cmd, "projected:batch-1:0", "live")
        .unwrap();
    assert!(core
        .store
        .runtime("one", "sync-control:projected:batch-1:0")
        .unwrap()
        .is_some());
    assert!(core
        .store
        .runtime("one", "projected:batch-1:0")
        .unwrap()
        .is_some());
    let remaining = core
        .moment_notices("one", MomentNoticeQuery::new(None, Some(10), true).unwrap())
        .await
        .unwrap();
    assert_eq!(
        remaining.items.iter().map(|n| n.at).collect::<Vec<_>>(),
        [300]
    );
    assert_eq!(
        read_events(&core),
        [MomentNoticeReadEvent {
            origin: MomentNoticeReadOrigin::Remote,
            up_to: Some(200),
            updated: 2,
        }]
    );

    // Simulating crash-replay before the receipt was visible does not emit twice.
    core.store
        .clear_runtime("one", "projected:batch-1:0")
        .unwrap();
    core.apply_sync_command("one", &partial_cmd, "projected:batch-1:0", "live")
        .unwrap();
    assert_eq!(read_events(&core).len(), 1);

    // Another opcode 7 function (not MomentsUnreadMsgStatus) stays skipped and
    // leaves notice 300 unread.
    let other_xml =
        r#"<msg><op id="7"><name>MomentsTimelineStatus</name><arg>999</arg></op></msg>"#;
    let other_cmd = status_notify_command(OWN, OWN, other_xml);
    core.apply_sync_command("one", &other_cmd, "projected:batch-1:1", "live")
        .unwrap();
    assert!(core
        .store
        .runtime("one", "skipped-control:projected:batch-1:1")
        .unwrap()
        .is_some());
    assert_eq!(read_events(&core).len(), 1);
    assert_eq!(
        core.moment_notices("one", MomentNoticeQuery::new(None, Some(10), true).unwrap())
            .await
            .unwrap()
            .items
            .len(),
        1
    );

    // Empty arg (cutoff 0) clears the remaining unread notice.
    let clear_all_xml = r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg/></op></msg>"#;
    let clear_all_cmd = status_notify_command(OWN, OWN, clear_all_xml);
    core.apply_sync_command("one", &clear_all_cmd, "projected:batch-1:2", "live")
        .unwrap();
    assert!(core
        .moment_notices("one", MomentNoticeQuery::new(None, Some(10), true).unwrap())
        .await
        .unwrap()
        .items
        .is_empty());
    assert_eq!(
        read_events(&core),
        [
            MomentNoticeReadEvent {
                origin: MomentNoticeReadOrigin::Remote,
                up_to: Some(200),
                updated: 2,
            },
            MomentNoticeReadEvent {
                origin: MomentNoticeReadOrigin::Remote,
                up_to: None,
                updated: 1,
            },
        ]
    );
}

#[test]
fn incoming_opcode_7_succeeds_without_sns_database() {
    let upstream = Arc::new(ReadSyncUpstream::default());
    let (_temp, core) = core_with_upstream(upstream);
    let (location, _) = core.profile_location_keys("one").unwrap();
    let sns_db = location.root().join("db_storage/sns/sns.db");
    if sns_db.exists() {
        std::fs::remove_file(&sns_db).unwrap();
    }
    let xml = r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>500</arg></op></msg>"#;
    let cmd = status_notify_command(OWN, OWN, xml);
    core.apply_sync_command("one", &cmd, "projected:batch-2:0", "live")
        .unwrap();
    assert!(!sns_db.exists());
    assert_eq!(
        read_events(&core),
        [MomentNoticeReadEvent {
            origin: MomentNoticeReadOrigin::Remote,
            up_to: Some(500),
            updated: 0,
        }]
    );
}

#[test]
fn incoming_opcode_7_skips_when_sns_table_schema_is_unsupported() {
    use base64::Engine as _;

    let upstream = Arc::new(ReadSyncUpstream::default());
    let (temp, core) = core_with_upstream(upstream);
    seed_notices(&core, &[100, 200]);

    // Add an unexpected column to SnsMessage_tmp3 so wechat_profile refuses the write
    // with ProfileError::UnsupportedSchema.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let exported = temp.path().join("data/exported-keys.json");
    keys.write_new(&exported).unwrap();
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&exported).unwrap()).unwrap();
    let encoded = value["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["relativePath"] == "sns/sns.db")
        .unwrap()["rawPageKeyBase64"]
        .as_str()
        .unwrap();
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let hex: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
    let db = rusqlite::Connection::open(location.root().join("db_storage/sns/sns.db")).unwrap();
    db.execute_batch(&format!(
        "PRAGMA key=\"x'{hex}'\";PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;\
         ALTER TABLE SnsMessage_tmp3 ADD COLUMN unexpected_extra INTEGER;"
    ))
    .unwrap();
    drop(db);

    let xml = r#"<msg><op id="7"><name>MomentsUnreadMsgStatus</name><arg>200</arg></op></msg>"#;
    let cmd = status_notify_command(OWN, OWN, xml);
    let receipt = "projected:batch-schema:0";
    core.apply_sync_command("one", &cmd, receipt, "live")
        .unwrap();

    // Command was skipped cleanly with raw bytes sealed so the sync cursor advances.
    assert!(core.store.runtime("one", receipt).unwrap().is_some());
    assert!(core
        .store
        .runtime("one", &format!("sync-control:{receipt}"))
        .unwrap()
        .is_some());
    let skipped = core
        .store
        .runtime("one", &format!("skipped-control:{receipt}"))
        .unwrap()
        .expect("skipped control marker");
    let skipped_json: serde_json::Value = serde_json::from_slice(&skipped).unwrap();
    assert_eq!(skipped_json["reason"], "unsupported_sync_control");
    assert_eq!(skipped_json["classification"], "status_notification");
    assert!(read_events(&core).is_empty());
}
