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

/// A signed-in account with a managed profile and a healthy push connection.
fn connected() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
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
