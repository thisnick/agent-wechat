//! Core tests for incoming cross-device Moments feed read projection
//! (AddMsg type 51 opcode 9 `MomentsTimelineStatus`): cutoff progression,
//! crash-replay deduplication, absent `sns.db`, and unsupported `SnsTopItem_1`
//! schema skip behavior.
use crate::moments_sync::tests::{fixture, login_state, MomentsLab, OWN};
use crate::{Core, MomentFeedReadEvent, MomentFeedReadOrigin};
use std::sync::Arc;
use wechat_profile::MomentSyncWrite;
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;
use wechat_store::EventKind;

fn seed_top_item(core: &Core, tid: u64, create_time: u32) {
    core.ensure_moments_database("one", &login_state()).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-top-item").unwrap();
    wechat_profile::apply_moments_sync(
        &location,
        &keys,
        &[MomentSyncWrite::TopItem {
            tid,
            username: "wxid_friend".into(),
            create_time,
        }],
        &options,
    )
    .unwrap();
}

fn feed_read_events(core: &Core) -> Vec<MomentFeedReadEvent> {
    core.store
        .events("one", 0, 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::MomentFeedRead.as_str())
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
async fn incoming_opcode_9_applies_cutoff_clears_indicator_and_deduplicates_replay() {
    let lab = Arc::new(MomentsLab::default());
    let (_temp, core) = fixture(lab);
    let tid = (1u64 << 63) + 42;
    seed_top_item(&core, tid, 500);

    // Delayed older remote cutoff advances last_read_time but leaves the newer post unread.
    let older_xml =
        r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>400,400</arg></op></msg>"#;
    let older_cmd = status_notify_command(OWN, OWN, older_xml);
    core.apply_sync_command("one", &older_cmd, "projected:batch-feed:0", "live")
        .unwrap();
    assert!(core
        .store
        .runtime("one", "sync-control:projected:batch-feed:0")
        .unwrap()
        .is_some());
    assert!(core
        .store
        .runtime("one", "projected:batch-feed:0")
        .unwrap()
        .is_some());
    let status = core.moments_status("one").await.unwrap();
    let feed = status.feed.expect("indicator row");
    assert!(feed.has_unread);
    assert_eq!(feed.last_read_at, Some(400));
    assert_eq!(
        feed_read_events(&core),
        [MomentFeedReadEvent {
            origin: MomentFeedReadOrigin::Remote,
            up_to: Some(400),
            cleared: false,
        }]
    );

    // Simulating crash-replay before the receipt was visible does not emit a second event.
    core.store
        .clear_runtime("one", "projected:batch-feed:0")
        .unwrap();
    core.apply_sync_command("one", &older_cmd, "projected:batch-feed:0", "live")
        .unwrap();
    assert_eq!(feed_read_events(&core).len(), 1);

    // Remote cutoff covering create_time clears has_unread and emits cleared=true.
    let clear_xml =
        r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>600</arg></op></msg>"#;
    let clear_cmd = status_notify_command(OWN, OWN, clear_xml);
    core.apply_sync_command("one", &clear_cmd, "projected:batch-feed:1", "live")
        .unwrap();
    let cleared = core.moments_status("one").await.unwrap().feed.unwrap();
    assert!(!cleared.has_unread);
    assert_eq!(cleared.last_read_at, Some(600));
    assert_eq!(
        feed_read_events(&core),
        [
            MomentFeedReadEvent {
                origin: MomentFeedReadOrigin::Remote,
                up_to: Some(400),
                cleared: false,
            },
            MomentFeedReadEvent {
                origin: MomentFeedReadOrigin::Remote,
                up_to: Some(600),
                cleared: true,
            },
        ]
    );
}

#[test]
fn incoming_opcode_9_succeeds_without_sns_database() {
    let lab = Arc::new(MomentsLab::default());
    let (_temp, core) = fixture(lab);
    let (location, _) = core.profile_location_keys("one").unwrap();
    let sns_db = location.root().join("db_storage/sns/sns.db");
    if sns_db.exists() {
        std::fs::remove_file(&sns_db).unwrap();
    }
    let _ = std::fs::remove_file(sns_db.with_extension("db-wal"));
    let _ = std::fs::remove_file(sns_db.with_extension("db-shm"));
    let xml = r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>500</arg></op></msg>"#;
    let cmd = status_notify_command(OWN, OWN, xml);
    core.apply_sync_command("one", &cmd, "projected:batch-feed-empty:0", "live")
        .unwrap();
    assert!(!sns_db.exists());
    assert_eq!(
        feed_read_events(&core),
        [MomentFeedReadEvent {
            origin: MomentFeedReadOrigin::Remote,
            up_to: Some(500),
            cleared: false,
        }]
    );
}

#[test]
fn incoming_opcode_9_skips_when_top_item_schema_is_unsupported() {
    use base64::Engine as _;

    let lab = Arc::new(MomentsLab::default());
    let (temp, core) = fixture(lab);
    seed_top_item(&core, (1u64 << 63) + 9, 500);

    // Add an unexpected column to SnsTopItem_1 so wechat_profile refuses the write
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
         ALTER TABLE SnsTopItem_1 ADD COLUMN unexpected_extra INTEGER;"
    ))
    .unwrap();
    drop(db);

    let xml = r#"<msg><op id="9"><name>MomentsTimelineStatus</name><arg>500</arg></op></msg>"#;
    let cmd = status_notify_command(OWN, OWN, xml);
    let receipt = "projected:batch-feed-schema:0";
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
    assert!(feed_read_events(&core).is_empty());
}
