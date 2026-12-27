//! Repeated position saves until the profile's 4 MiB position file is full.
//! Everything here is synthetic. The positions are far larger than real ones,
//! so the file fills in a few saves instead of many thousands.
use super::super::sync_projection::encrypted_roundtrip::state;
use super::super::worker_loop::WorkerSchedule;
use super::*;
use wechat_protocol::protobuf as p;

const FILE_LIMIT: u64 = 4 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(120);
/// Enough saves to pass the limit: each position is about 500 KiB.
const SAVES: u32 = 12;

/// A valid sync position of about 500 KiB; each `value` gives another one.
fn position(value: u32) -> Vec<u8> {
    let entries = 40_000u32;
    let mut out = vec![p::uint(1, entries.into())];
    for key in 0..entries {
        // Fixed-width varints, so every position has the same size.
        let entry = p::message(&[
            p::uint(1, (1_000_000 + key).into()),
            p::uint(2, (300_000_000 + value).into()),
        ]);
        out.push(p::bytes(2, &entry.unwrap()));
    }
    p::message(&out).unwrap()
}

/// Answers nothing, so that no pass can reach a server.
struct NoNetwork;

impl crate::upstream::Upstream for NoNetwork {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
}

fn offline_core(store: Arc<Store>) -> Arc<Core> {
    Core::with_upstream(store, None, Arc::new(NoNetwork)).unwrap()
}

/// A signed-in account with a managed profile and a healthy push connection.
fn connected() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = offline_core(store);
    core.test_managed_profile("one", &state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
    (directory, core)
}

/// Record `value` as the received position, as an applied sync batch does.
fn receive(core: &Core, value: u32) {
    let sealed = core
        .vault
        .seal("one", "received-cursor", &position(value))
        .unwrap();
    core.store.restore_received_cursor("one", &sealed).unwrap();
}

fn position_file(core: &Core) -> std::path::PathBuf {
    let binding = core.identity_binding("one").unwrap().unwrap();
    let identity = core.read_bound_identity("one", &binding).unwrap();
    let (location, _) = core.profile_location_keys("one").unwrap();
    wechat_profile::account_sync_store_path(&location, &identity).unwrap()
}

fn file_size(core: &Core) -> u64 {
    std::fs::metadata(position_file(core)).unwrap().len()
}

fn journal_size(core: &Core) -> usize {
    let journal = core.store.runtime("one", "cursor-publication").unwrap();
    journal.map_or(0, |sealed| sealed.len())
}

/// The states of the account's `account.connection` events, in order.
fn connection_states(core: &Core) -> Vec<String> {
    let events = core.store.events("one", 0, 200).unwrap();
    events
        .into_iter()
        .filter(|event| event.kind == "account.connection")
        .map(|event| event.data["state"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn position_saves_continue_after_the_profile_file_fills_up() {
    let (_directory, core) = connected();
    for value in 1..=SAVES {
        receive(&core, value);
        let saved = core.publish_profile_checkpoint("one");
        let size = file_size(&core);
        assert!(size <= FILE_LIMIT, "save {value} left {size} bytes");
        assert!(
            saved.is_ok(),
            "save {value} of {SAVES} failed with \"{:#}\"; file {size} of {FILE_LIMIT} bytes, \
             retry record {} bytes",
            saved.unwrap_err(),
            journal_size(&core),
        );
        assert!(!core.store.pending_cursor_projection("one").unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_profile_file_does_not_stop_housekeeping_or_report_the_connection() {
    let (_directory, core) = connected();
    let mut schedule = WorkerSchedule::new(&core, "one");
    let mut value = 0;
    // The worker itself saves each position, until one stays unsaved.
    while value < SAVES && !core.store.pending_cursor_projection("one").unwrap() {
        assert_eq!(connection_states(&core), Vec::<String>::new());
        value += 1;
        receive(&core, value);
        let pass = core.worker_pass("one", &mut schedule, &Instant::now);
        assert!(tokio::time::timeout(DEADLINE, pass).await.unwrap());
    }
    // Nothing new arrives; the same housekeeping runs again.
    let again = core.worker_pass("one", &mut schedule, &Instant::now);
    assert!(tokio::time::timeout(DEADLINE, again).await.unwrap());
    let tick = core.tick_with_poll_heartbeat("one", false).await;
    assert!(core.push_connected("one"));
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
    let error = tick.as_ref().err().map(|error| format!("{error:#}"));
    assert_eq!(
        (connection_states(&core), error),
        (Vec::new(), None),
        "after {value} positions, with push connected and no batch pending; next pass in {} s, \
         file {} bytes",
        schedule.delay,
        file_size(&core),
    );
}

/// The profile's message store as versions that only appended left it in use:
/// 4 MiB with 10,997 records of one key, 307 bytes free. `last` is the current
/// position, which is as long as `value`'s.
fn full_store(core: &Core, last: &[u8]) -> (Vec<u8>, Vec<u8>) {
    const RECORDS: usize = 10_997;
    const USED: usize = 4_193_993;
    let length = |mut value: usize, out: &mut Vec<u8>| {
        while value >= 128 {
            out.push(value as u8 | 128);
            value >>= 7;
        }
        out.push(value as u8);
    };
    let record = |value: &[u8]| {
        let mut out = b"\x11mmkv_key_sync_key".to_vec();
        let value = wechat_profile::mmkv_string_value(value).unwrap();
        length(value.len(), &mut out);
        out.extend(value.iter());
        out
    };
    let last = record(last);
    // Every record but the last adds 22 bytes to its value.
    let values = USED - 1 - last.len() - (RECORDS - 1) * 22;
    let longer = values % (RECORDS - 1);
    let mut plain = vec![0];
    for save in 0..RECORDS - 1 {
        let length = values / (RECORDS - 1) + usize::from(save < longer);
        plain.extend(record(&vec![save as u8; length]));
    }
    plain.extend(last);
    assert_eq!(plain.len(), USED);
    let mut metadata = std::fs::read(position_file(core).with_extension("crc")).unwrap();
    let binding = core.identity_binding("one").unwrap().unwrap();
    let username = core.read_bound_identity("one", &binding).unwrap().username;
    let cipher = openssl::symm::encrypt(
        openssl::symm::Cipher::aes_128_cfb128(),
        &wechat_profile::account_mmkv_key(&username).unwrap(),
        Some(&metadata[12..28]),
        &plain,
    )
    .unwrap();
    let mut data = vec![0; FILE_LIMIT as usize];
    data[4..4 + USED].copy_from_slice(&cipher);
    metadata[..4].copy_from_slice(&crc32fast::hash(&cipher).to_le_bytes());
    metadata[28..32].copy_from_slice(&(USED as u32).to_le_bytes());
    (data, metadata)
}

/// A valid sync position of an ordinary size.
fn small_position(value: u32) -> Vec<u8> {
    let mut out = vec![p::uint(1, 36)];
    for key in 1..=36 {
        let entry = p::message(&[p::uint(1, key), p::uint(2, (300_000_000 + value).into())]);
        out.push(p::bytes(2, &entry.unwrap()));
    }
    p::message(&out).unwrap()
}

fn receive_small(core: &Core, value: u32) -> Vec<u8> {
    let sealed = core
        .vault
        .seal("one", "received-cursor", &small_position(value))
        .unwrap();
    core.store.restore_received_cursor("one", &sealed).unwrap();
    sealed
}

/// An account whose message store is full, as the append-only versions left
/// it: position 1 is saved, and the journal of position 2 can't be finished by
/// an append. That journal has none of the fields added since.
fn stuck() -> (tempfile::TempDir, Arc<Core>) {
    let (directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    let path = position_file(&core);
    let (data, metadata) = full_store(&core, &small_position(1));
    std::fs::write(&path, &data).unwrap();
    std::fs::write(path.with_extension("crc"), &metadata).unwrap();
    let received = receive_small(&core, 2);
    let binding = core.identity_binding("one").unwrap().unwrap();
    let journal = json!({
        "username": core.read_bound_identity("one", &binding).unwrap().username,
        "data": data,
        "metadata": metadata,
        "cursor": small_position(2),
        "received": received,
    });
    let sealed = core
        .vault
        .seal(
            "one",
            "cursor-publication",
            &serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
    assert!(core
        .store
        .stage_cursor_projection("one", &received, &sealed)
        .unwrap());
    (directory, core)
}

/// The position the profile holds now.
fn saved(core: &Core) -> Vec<u8> {
    let path = position_file(core);
    let binding = core.identity_binding("one").unwrap().unwrap();
    wechat_profile::read_account_position(
        &std::fs::read(&path).unwrap(),
        &std::fs::read(path.with_extension("crc")).unwrap(),
        &core.read_bound_identity("one", &binding).unwrap().username,
        wechat_profile::AccountPosition::Messages,
    )
    .unwrap()
    .to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_stuck_on_a_full_store_recovers_on_its_next_pass() {
    let (directory, core) = stuck();
    let database = directory
        .path()
        .join("data/accounts/one/agent/control.sqlite");
    assert!(journal_size(&core) > 8 * 1024 * 1024);
    let mut schedule = WorkerSchedule::new(&core, "one");
    let pass = core.worker_pass("one", &mut schedule, &Instant::now);
    assert!(tokio::time::timeout(DEADLINE, pass).await.unwrap());
    assert_eq!(saved(&core), small_position(2));
    assert_eq!(file_size(&core), 4096);
    assert_eq!(journal_size(&core), 0);
    assert!(!core.store.pending_cursor_projection("one").unwrap());
    assert_eq!(connection_states(&core), Vec::<String>::new());
    // The stored retry record's space is given back by the regular clean-up.
    let mut passes = 0;
    while core.store.compact_control("one").unwrap() {
        passes += 1;
        assert!(passes < 20, "clean-up never finishes");
    }
    let size = std::fs::metadata(&database).unwrap().len();
    assert!(size < 6 * 1024 * 1024, "control.sqlite kept {size} bytes");
    // Later saves are small, whichever way they save.
    for value in 3..40 {
        receive_small(&core, value);
        core.publish_profile_checkpoint("one").unwrap();
        assert_eq!(saved(&core), small_position(value));
        assert_eq!(file_size(&core), 4096);
    }
    let counts = core.position_save_counts();
    let journals: u64 = counts.journal_bytes.values().sum();
    let first = 8 * 1024 * 1024;
    assert!(journals > first);
    receive_small(&core, 40);
    core.publish_profile_checkpoint("one").unwrap();
    let last = core
        .position_save_counts()
        .journal_bytes
        .values()
        .sum::<u64>()
        - journals;
    assert!(last < 50 * 1024, "a retry record of {last} bytes");
}

#[test]
fn a_restart_between_the_two_files_of_a_rewrite_finishes_it() {
    let (directory, core) = stuck();
    let sealed = core
        .store
        .runtime("one", "cursor-publication")
        .unwrap()
        .unwrap();
    let plain = core
        .vault
        .open_record("one", "cursor-publication", &sealed)
        .unwrap();
    let journal: CursorPublication = serde_json::from_slice(&plain).unwrap();
    assert!(!journal.rewrite);
    let staged = journal.save().stage(journal.rewrite).unwrap();
    assert!(staged.is_rewrite());
    let path = position_file(&core);
    // Two of three steps: the prepared metadata and the data file.
    let mut left = 2;
    let options = core.write_options("one", "synthetic-stop").unwrap();
    wechat_profile::publish_mmkv_append_guarded(&path, &staged, &options, || {
        left -= 1;
        left >= 0
    })
    .unwrap_err();
    let metadata = std::fs::read(path.with_extension("crc")).unwrap();
    assert!(wechat_profile::mmkv_rewrite_unfinished(
        &std::fs::read(&path).unwrap(),
        &metadata
    ));
    drop(core);
    let root = directory.path().join("data");
    let store = Arc::new(Store::open_existing(&root).unwrap());
    let core = offline_core(store);
    // The new position is readable before the save is finished.
    assert_eq!(saved(&core), small_position(2));
    core.publish_profile_checkpoint("one").unwrap();
    assert_eq!(saved(&core), small_position(2));
    assert_eq!(
        std::fs::read(path.with_extension("crc")).unwrap(),
        staged.metadata()
    );
    assert!(!core.store.pending_cursor_projection("one").unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_position_save_neither_stops_the_pass_nor_hides_a_failed_connection() {
    let (_directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    // Something else changed the profile's position: saves are refused.
    let path = position_file(&core);
    let mut metadata = std::fs::read(path.with_extension("crc")).unwrap();
    metadata[0] ^= 1;
    std::fs::write(path.with_extension("crc"), &metadata).unwrap();
    receive_small(&core, 2);
    let outcome = core.tick_with_poll_heartbeat("one", false).await.unwrap();
    assert!(outcome.push_connected);
    let failed = |core: &Core, work| core.sync_counts().get(&work).copied().unwrap_or_default();
    let checkpoint = crate::SyncWork::ProfileCheckpointFailed;
    assert_eq!(failed(&core, checkpoint), 1);
    assert_eq!(
        std::fs::read(path.with_extension("crc")).unwrap(),
        metadata,
        "a store that doesn't match its checksum was changed"
    );
    let mut schedule = WorkerSchedule::new(&core, "one");
    let pass = core.worker_pass("one", &mut schedule, &Instant::now);
    assert!(tokio::time::timeout(DEADLINE, pass).await.unwrap());
    assert_eq!(connection_states(&core), Vec::<String>::new());
    // Without push the same pass polls, and the poll's own failure still
    // reports the connection.
    core.push_health.lock().unwrap().clear();
    let mut schedule = WorkerSchedule::new(&core, "one");
    let pass = core.worker_pass("one", &mut schedule, &Instant::now);
    assert!(tokio::time::timeout(DEADLINE, pass).await.unwrap());
    assert_eq!(connection_states(&core), ["connection_unavailable"]);
    assert_eq!(failed(&core, checkpoint), 3);
    let polls = core.sync_counts().into_iter().filter(|(work, _)| {
        matches!(
            work,
            crate::SyncWork::WorkerPassFailed {
                push_connected: false,
                ..
            }
        )
    });
    assert_eq!(polls.map(|(_, count)| count).sum::<u64>(), 1);
}

/// A valid contact sync position.
fn contact_position(value: u32) -> Vec<u8> {
    let entry = p::message(&[p::uint(1, 1), p::uint(2, (300_000_000 + value).into())]);
    p::bytes(1, &entry.unwrap())
}

#[test]
fn the_shared_store_stays_readable_for_one_stream_while_the_other_rewrites_it() {
    use super::super::contact_sync::{ContactCheckpointGuard, Publication};
    let (directory, core) = connected();
    let receive = |core: &Core, key: &str, value: &[u8]| {
        let sealed = core.vault.seal("one", key, value).unwrap();
        core.store.put_runtime("one", key, &sealed).unwrap();
    };
    let publish =
        |core: &Core| core.publish_contact_checkpoint_inner("one", ContactCheckpointGuard::Offline);
    // The profile's store starts at 64 KiB. Enough saves for its records to pass
    // the 4 KiB a fresh store has, and to rewrite it several times.
    for value in 1..400 {
        receive(&core, "contact-received-cursor", &contact_position(value));
        publish(&core).unwrap();
        assert_eq!(
            core.profile_contact_cursor("one").unwrap(),
            contact_position(value)
        );
    }
    // What a save costs doesn't depend on the saves before it.
    let counts = core.position_save_counts();
    assert_eq!(counts.saves.values().sum::<u64>(), 399);
    for (name, counted, most) in [
        ("writtenBytes", &counts.written_bytes, 73_728),
        ("fileBytes", &counts.file_bytes, 65_536),
        ("journalBytes", &counts.journal_bytes, 288 * 1024),
    ] {
        assert!(
            counted.values().sum::<u64>() <= most * 399,
            "{name}: {counted:?}"
        );
    }
    let (_, identity, path) = core.contact_store("one").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 4096);
    // The WeCom stream saved something too, and the next contact save stops
    // between the two files of a rewrite.
    let options = core.write_options("one", "synthetic").unwrap();
    let staged = wechat_profile::stage_account_openim_sync_buffer(
        &std::fs::read(&path).unwrap(),
        &std::fs::read(path.with_extension("crc")).unwrap(),
        &identity.username,
        b"wecom",
    )
    .unwrap();
    wechat_profile::publish_mmkv_append(&path, &staged, &options).unwrap();
    let position = wechat_profile::AccountPosition::Contacts;
    let journal = Publication {
        username: identity.username.clone(),
        data: std::fs::read(&path).unwrap(),
        metadata: std::fs::read(path.with_extension("crc")).unwrap(),
        cursor: contact_position(400),
        received: Vec::new(),
        rewrite: true,
    };
    receive(&core, "contact-received-cursor", &journal.cursor);
    let staged = journal.save(position).stage(true).unwrap();
    let purpose = "contact-cursor-publication";
    let plain = serde_json::to_vec(&journal).unwrap();
    let sealed = core.vault.seal("one", purpose, &plain).unwrap();
    core.store.put_runtime("one", purpose, &sealed).unwrap();
    let mut left = 2;
    wechat_profile::publish_mmkv_append_guarded(&path, &staged, &options, || {
        left -= 1;
        left >= 0
    })
    .unwrap_err();
    drop(core);
    let store = Arc::new(Store::open_existing(&directory.path().join("data")).unwrap());
    let core = offline_core(store);
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"wecom");
    publish(&core).unwrap();
    assert_eq!(core.profile_openim_buffer("one").unwrap(), b"wecom");
    assert_eq!(
        core.profile_contact_cursor("one").unwrap(),
        contact_position(400)
    );
    assert_eq!(
        std::fs::read(path.with_extension("crc")).unwrap(),
        staged.metadata()
    );
}

/// Stop a rewrite of the store that holds `position` between its data file and
/// its final metadata, after journaling it as a save does. Returns the store's
/// path and the metadata still to be written.
fn stop_rewrite(
    core: &Core,
    position: wechat_profile::AccountPosition,
    stream: &str,
    value: &[u8],
) -> (std::path::PathBuf, Vec<u8>) {
    use super::super::contact_sync::Publication;
    let (_, identity, _) = core.contact_store("one").unwrap();
    let messages = position_file(core);
    let path = messages.ancestors().nth(2).unwrap().join(position.store());
    let journal = Publication {
        username: identity.username.clone(),
        data: std::fs::read(&path).unwrap(),
        metadata: std::fs::read(path.with_extension("crc")).unwrap(),
        cursor: value.to_vec(),
        received: Vec::new(),
        rewrite: true,
    };
    let put = |key: String, plain: &[u8]| {
        let sealed = core.vault.seal("one", &key, plain).unwrap();
        core.store.put_runtime("one", &key, &sealed).unwrap();
        sealed
    };
    let received = put(format!("{stream}received-cursor"), value);
    let mut plain = serde_json::to_value(&journal).unwrap();
    if position == wechat_profile::AccountPosition::Messages {
        plain["received"] = json!(received);
        // The fields are those of a real message journal.
        let real: CursorPublication = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(plain, serde_json::to_value(&real).unwrap());
    }
    let plain = serde_json::to_vec(&plain).unwrap();
    put(format!("{stream}cursor-publication"), &plain);
    let staged = journal.save(position).stage(true).unwrap();
    let options = core.write_options("one", "synthetic").unwrap();
    let mut left = 2;
    wechat_profile::publish_mmkv_append_guarded(&path, &staged, &options, || {
        left -= 1;
        left >= 0
    })
    .unwrap_err();
    (path, staged.metadata().to_vec())
}

#[test]
fn recovery_without_a_connection_finishes_a_stopped_save_of_the_wecom_position() {
    let (directory, core) = connected();
    let wecom = wechat_profile::AccountPosition::WeCom;
    let (path, metadata) = stop_rewrite(&core, wecom, "openim-", b"wecom");
    drop(core);
    let store = Arc::new(Store::open_existing(&directory.path().join("data")).unwrap());
    let core = offline_core(store);
    core.recover_projection("one").unwrap();
    assert_eq!(std::fs::read(path.with_extension("crc")).unwrap(), metadata);
    let left = core.store.runtime("one", "openim-cursor-publication");
    assert!(left.unwrap().is_none());
}

/// An app message (type 49) that can't be applied: its row needs the app type it doesn't give.
const UNREADABLE: &[u8] = b"<msg><appmsg/></msg>";

/// Receive one message, with sync position 3, that is still to be applied.
fn stage_message(core: &Core, kind: u32, body: &[u8]) {
    use super::super::sync_projection::encrypted_roundtrip::add;
    let batch = wechat_protocol::wire::SyncBatch {
        code: 0,
        flags: 0,
        cursor: small_position(3),
        continuation: false,
        commands: vec![add(kind, "peer", "synthetic_self", body, 47, 105)],
    };
    let plain = serde_json::to_vec(&batch).unwrap();
    let payload = core.vault.seal("one", "apply:staged", &plain).unwrap();
    let cursor = core.vault.seal("one", "received-cursor", &batch.cursor);
    core.store
        .stage_sync("one", "staged", &payload, &cursor.unwrap())
        .unwrap();
}

#[test]
fn a_finished_rewrite_makes_way_for_a_newer_position() {
    let (_directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    let messages = wechat_profile::AccountPosition::Messages;
    stop_rewrite(&core, messages, "", &small_position(2));
    stage_message(&core, 1, b"synthetic");
    let recovered = core.recover_projection("one").unwrap();
    assert_eq!(recovered["projectedCommands"], 1, "{recovered}");
    assert_eq!(recovered["finishedRewrites"], json!([messages.store()]));
    assert_eq!(recovered["failedPositionSaves"], json!([]));
    assert_eq!(saved(&core), small_position(3));
    assert!(!core.store.pending_cursor_projection("one").unwrap());
}

#[test]
fn a_position_file_that_fails_holds_back_neither_the_other_nor_pending_updates() {
    use wechat_profile::AccountPosition;
    for signed_in in [true, false] {
        let (_directory, core) = connected();
        receive_small(&core, 1);
        core.publish_profile_checkpoint("one").unwrap();
        let (messages, contacts) = (AccountPosition::Messages, AccountPosition::Contacts);
        let (damaged, _) = stop_rewrite(&core, messages, "", &small_position(2));
        let (path, metadata) = stop_rewrite(&core, contacts, "contact-", &contact_position(2));
        std::fs::remove_file(damaged.with_extension("crc")).unwrap();
        stage_message(&core, 1, b"synthetic");
        if !signed_in {
            core.logout_local("one").unwrap();
        }
        let recovered = core.recover_projection("one").unwrap();
        assert_eq!(recovered["projectedCommands"], u32::from(signed_in));
        assert_eq!(recovered["pendingBatches"], u32::from(!signed_in));
        assert_eq!(recovered["signedOut"] == true, !signed_in);
        assert_eq!(recovered["finishedRewrites"], json!([contacts.store()]));
        let failed = recovered["failedPositionSaves"].as_array().unwrap();
        assert_eq!(failed.len(), 1, "{recovered}");
        assert_eq!(failed[0]["file"], messages.store());
        assert!(!failed[0]["error"].as_str().unwrap().is_empty());
        let current = std::fs::read(path.with_extension("crc")).unwrap();
        assert_eq!(current, metadata);
    }
}

#[test]
fn recovery_while_signed_out_leaves_held_batches_as_they_are() {
    let (_directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    stage_message(&core, 49, UNREADABLE);
    core.recover_projection("one").unwrap();
    assert_eq!(core.store.blocked_sync_count("one").unwrap(), 1);
    let contacts = wechat_profile::AccountPosition::Contacts;
    stop_rewrite(&core, contacts, "contact-", &contact_position(2));
    core.logout_local("one").unwrap();
    let recovered = core.recover_projection("one").unwrap();
    assert_eq!(recovered["signedOut"], true);
    assert_eq!(recovered["pendingBatches"], 1);
    assert_eq!(core.store.blocked_sync_count("one").unwrap(), 1);
}

#[test]
fn a_rewrite_that_sign_out_stopped_is_finished_without_signing_in() {
    use wechat_profile::AccountPosition;
    let (directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    let stopped = [
        stop_rewrite(&core, AccountPosition::Messages, "", &small_position(2)),
        stop_rewrite(
            &core,
            AccountPosition::Contacts,
            "contact-",
            &contact_position(2),
        ),
    ];
    core.logout_local("one").unwrap();
    drop(core);
    let store = Arc::new(Store::open_existing(&directory.path().join("data")).unwrap());
    let core = offline_core(store);
    let recovered = core.recover_projection("one").unwrap();
    assert_eq!(recovered["pendingBatches"], 0);
    for (path, metadata) in &stopped {
        let current = std::fs::read(path.with_extension("crc")).unwrap();
        assert_eq!(&current, metadata, "{}", path.display());
    }
    assert_eq!(saved(&core), small_position(2));
    // Nothing is left that recovery can do while signed out.
    let error = core.recover_projection("one").unwrap_err();
    assert!(codes::AUTH_REQUIRED.is(&error), "{error:#}");
}

#[test]
fn a_stopped_rewrite_is_finished_while_a_later_batch_is_held() {
    let (_directory, core) = connected();
    receive_small(&core, 1);
    core.publish_profile_checkpoint("one").unwrap();
    let messages = wechat_profile::AccountPosition::Messages;
    let (path, metadata) = stop_rewrite(&core, messages, "", &small_position(2));
    stage_message(&core, 49, UNREADABLE);
    let recovered = core.recover_projection("one").unwrap();
    assert_eq!(recovered["pendingBatches"], 1, "{recovered}");
    let current = std::fs::read(path.with_extension("crc")).unwrap();
    assert_eq!(current, metadata);
    // The files have the position from before the held batch, and the save is
    // still pending.
    assert_eq!(saved(&core), small_position(2));
    assert!(core.store.pending_cursor_projection("one").unwrap());
}

#[test]
fn a_failure_that_repeats_is_logged_once_in_a_while() {
    let (_directory, core) = connected();
    let last = |core: &Core| {
        let logged = core.logged_failures.lock().unwrap();
        logged.values().next().cloned().unwrap()
    };
    core.log_failure("one", "synthetic", &anyhow::anyhow!("first"));
    let first = last(&core);
    core.log_failure("one", "synthetic", &anyhow::anyhow!("first"));
    assert_eq!(last(&core), first);
    core.log_failure("one", "synthetic", &anyhow::anyhow!("second"));
    assert_eq!(last(&core).0, "second");
}
