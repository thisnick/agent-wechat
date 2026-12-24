use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use wechat_profile::{MessageProjection, RawFields, SqlValue};

/// The form older versions saved: a frame without its content size.
#[expect(clippy::disallowed_methods)]
fn older_field(content: &str) -> SqlValue {
    let frame = zstd::stream::encode_all(content.as_bytes(), 3).unwrap();
    SqlValue::Blob(STANDARD.encode(frame))
}

fn save_message(core: &Core, server: u32, source: SqlValue) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "older-message").unwrap();
    let mut fields = RawFields::from([
        (
            "message_content".into(),
            SqlValue::Text(format!("message {server}")),
        ),
        ("source".into(), source),
        ("compress_content".into(), SqlValue::Text(String::new())),
    ]);
    for (key, value) in [
        ("local_type", 1),
        ("sort_seq", server),
        ("create_time", server),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", server),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 4),
    ] {
        fields.insert(key.into(), SqlValue::Integer(value.to_string()));
    }
    let message = MessageProjection {
        peer: "peer".into(),
        sender: "peer".into(),
        from: "peer".into(),
        to: "synthetic_self".into(),
        server_message_id: server.to_string(),
        fields,
        packed_other_fields: vec![88, 0],
    };
    wechat_profile::apply_message_projection(&location, &keys, &message, &options).unwrap();
}

/// An account that is connected and whose profile has `messages` messages in
/// the older form.
fn fixture(messages: u32) -> (tempfile::TempDir, Arc<Core>) {
    let (temp, core) = super::super::groups::tests::fixture();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    for server in 1..=messages {
        save_message(&core, server, older_field("<msgsource/>"));
    }
    (temp, core)
}

fn done(core: &Core) -> bool {
    core.store.runtime("one", DONE_KEY).unwrap().is_some()
}

/// The repair is over, and a second look at the whole profile finds nothing.
fn assert_all_repaired(core: &Core) {
    assert!(done(core));
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "check").unwrap();
    let mut from = None;
    loop {
        let pass =
            wechat_profile::apply_compressed_field_sizes(&location, &keys, from.as_ref(), &options)
                .unwrap();
        assert_eq!((pass.repaired, pass.unreadable), (0, 0));
        from = pass.next;
        if from.is_none() {
            return;
        }
    }
}

#[tokio::test]
async fn messages_arrive_during_a_repair_and_none_changes() {
    // One more than a pass saves.
    let (_temp, core) = fixture(501);
    let Pass::Saved(first) = core.compressed_field_pass("one", None).await.unwrap() else {
        panic!("the first pass saved nothing");
    };
    assert_eq!(first.repaired, 500);
    assert!(first.next.is_some() && !done(&core));

    // The lock is free between passes. The daemon then stops, so the next
    // run starts from the beginning.
    save_message(&core, 502, older_field("<msgsource/>"));
    assert!(core.repair_compressed_fields("one", Duration::ZERO).await);
    assert_all_repaired(&core);
    let reader = core.profile_reader("one").unwrap();
    for server in 1..=502u32 {
        let found = reader
            .messages_by_server_id("peer", &server.to_string(), None)
            .unwrap();
        assert_eq!(found.len(), 1, "message {server}");
        assert_eq!(
            found[0].content.text.as_deref(),
            Some(format!("message {server}").as_str())
        );
    }
}

#[tokio::test]
async fn a_repair_runs_once_per_profile_and_only_while_connected() {
    let (_temp, core) = fixture(1);
    let state = |core: &Core| core.compressed_field_states().get("one").copied();
    // The account's history hasn't caught up yet.
    core.start_compressed_field_repair("one");
    assert_eq!(state(&core), None);

    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    assert!(!core.repair_compressed_fields("one", Duration::ZERO).await);
    assert!(!done(&core));

    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .put_runtime("one", "history-caught-up", b"1")
        .unwrap();
    core.start_compressed_field_repair("one");
    while state(&core) != Some(RepairState::Settled) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_all_repaired(&core);

    // The same profile is not read again.
    core.recheck_compressed_fields("one");
    assert_eq!(state(&core), None);
    let again = core.repair_some_compressed_fields("one", None).unwrap();
    assert!(matches!(again, Pass::AlreadyDone));
}

#[tokio::test]
async fn a_profile_with_a_database_that_does_not_open_stays_unmarked() {
    let (_temp, core) = fixture(1);
    let (location, _) = core.profile_location_keys("one").unwrap();
    let database = location.root().join("db_storage/message/message_0.db");
    let mut bytes = std::fs::read(&database).unwrap();
    bytes[..4096].fill(7);
    std::fs::write(&database, bytes).unwrap();
    assert!(core.repair_compressed_fields("one", Duration::ZERO).await);
    assert!(!done(&core));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_starts_a_repair_and_looks_again_after_a_disconnect() {
    let (_temp, core) = fixture(1);
    let set = |key: &str, value: &[u8]| core.store.put_runtime("one", key, value).unwrap();
    let state = || core.compressed_field_states().get("one").copied();
    set("history-caught-up", b"1");
    core.push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
    let mut schedule = super::super::worker_loop::WorkerSchedule::new(&core, "one");
    assert!(core.worker_pass("one", &mut schedule, &Instant::now).await);
    assert!(state().is_some());
    while state() != Some(RepairState::Settled) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_all_repaired(&core);

    set("desired", b"disconnected");
    assert!(core.worker_pass("one", &mut schedule, &Instant::now).await);
    assert_eq!(state(), None);
}
