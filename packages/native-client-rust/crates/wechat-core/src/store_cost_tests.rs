//! The store work one operation does, counted by `Store::counts` (#960):
//! connections opened, write transactions and empty write transactions on
//! `registry.sqlite` and `control.sqlite`. The expected numbers are written
//! out so a change in them shows in the diff; a failure lists every write by
//! the store call that made it. Work on the official profile's databases is
//! not counted.
use super::super::sync_projection::encrypted_roundtrip::{add, state};
use super::projection_tests::stage_source;
use super::*;
use wechat_protocol::wire::{SyncBatch, SyncCommand, TextSendResult};
use wechat_store::StoreCounts;

const DEADLINE: Duration = Duration::from_secs(20);

/// What an operation cost: connections opened and write transactions, with
/// no write transaction that changed nothing.
#[track_caller]
fn assert_cost(work: &StoreCounts, opens: u64, writes: u64) {
    let described = work.describe();
    let opened: u64 = work.opens.values().sum();
    assert_eq!(opened, opens, "connections opened; {described}");
    let written = work.write_transaction_count();
    assert_eq!(written, writes, "write transactions; {described}");
    let empty = work.empty_write_count();
    assert_eq!(empty, 0, "empty write transactions; {described}");
}

fn batch(value: u64, commands: Vec<SyncCommand>) -> SyncBatch {
    let key = p::message(&[p::uint(1, 1), p::uint(2, value)]).unwrap();
    SyncBatch {
        code: 0,
        flags: 0,
        cursor: p::message(&[p::uint(1, 1), p::bytes(2, &key)]).unwrap(),
        continuation: false,
        commands,
    }
}

/// A signed-in account with a managed profile, as the sync tests use.
fn sync_fixture() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    (directory, core)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiving_one_text_costs_a_fixed_number_of_writes_and_no_opens() {
    let (_directory, core) = sync_fixture();
    // The first batch after start-up also records what the account has
    // seen; measure the second.
    let first = add(1, "peer", "synthetic_self", b"First text", 100, 100);
    core.commit_sync_batch("one", batch(1, vec![first]))
        .unwrap();
    let before = core.store.counts();
    let text = add(1, "peer", "synthetic_self", b"Counted text", 101, 101);
    core.commit_sync_batch("one", batch(2, vec![text])).unwrap();
    let work = core.store.counts().since(&before);
    assert_cost(&work, 0, 6);
}

/// Accepts every plain text send and says when it did.
struct AcceptsText {
    sent: tokio::sync::Notify,
}

impl crate::upstream::Upstream for AcceptsText {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn send_text_guarded(
        &self,
        _: &mut AccountState,
        _: &str,
        _: &str,
        _: u32,
        _: u32,
        before_submit: crate::upstream::TextSendGuard,
    ) -> Result<TextSendResult> {
        before_submit()?;
        self.sent.notify_one();
        Ok(TextSendResult {
            accepted: true,
            outer_code: 0,
            item_code: Some(0),
            server_message_id: Some("9001".into()),
            returned_destination_matches: true,
            returned_client_id_matches: true,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sending_one_text_costs_a_fixed_number_of_writes_and_no_opens() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let host = Arc::new(AcceptsText {
        sent: tokio::sync::Notify::new(),
    });
    let core = Core::with_upstream(store.clone(), None, host.clone()).unwrap();
    core.save_state("one", &state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    // Looked up before measuring: looking it up reads the registry.
    let gate = core.text_send_gate("one").unwrap();
    let before = store.counts();
    let send = core
        .send_text("one", "counted", "synthetic_peer", "Counted text")
        .await
        .unwrap();
    tokio::time::timeout(DEADLINE, host.sent.notified())
        .await
        .unwrap();
    // The send holds this gate until it has recorded the result.
    drop(tokio::time::timeout(DEADLINE, gate.lock()).await.unwrap());
    let work = store.counts().since(&before);
    assert_eq!(store.send("one", &send.id).unwrap().state, "accepted");
    assert_cost(&work, 0, 5);
}

#[test]
fn one_group_metadata_refresh_costs_a_fixed_number_of_writes_and_no_opens() {
    let (_temp, core) = super::super::groups::tests::fixture();
    super::super::groups::tests::make_group(&core);
    // A group update whose refreshed metadata is already fetched, so the
    // refresh only writes.
    stage_source(&core, false, 0, false);
    let before = core.store.counts();
    assert_eq!(core.refresh_incoming_groups("one", false).unwrap(), 1);
    let work = core.store.counts().since(&before);
    assert_cost(&work, 0, 7);
}

/// The store work of receiving one batch of `count` texts, each from a
/// different contact, after a first batch.
fn receive_texts(count: u32) -> StoreCounts {
    let (_directory, core) = sync_fixture();
    let first = add(1, "peer", "synthetic_self", b"First text", 100, 100);
    core.commit_sync_batch("one", batch(1, vec![first]))
        .unwrap();
    let texts = (0..count)
        .map(|index| {
            let peer = format!("peer-{index}");
            let id = 200 + index;
            add(1, &peer, "synthetic_self", b"Counted text", id.into(), id)
        })
        .collect();
    let before = core.store.counts();
    core.commit_sync_batch("one", batch(2, texts)).unwrap();
    core.store.counts().since(&before)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receiving_twice_the_texts_costs_at_most_twice_the_statements() {
    let five = receive_texts(5);
    let ten = receive_texts(10);
    let (at_five, at_ten) = (five.statement_count(), ten.statement_count());
    let described = format!("5: {}; 10: {}", five.describe(), ten.describe());
    // The rule: at most twice plus a constant. The constant is zero because
    // twice the smaller batch already counts its fixed per-batch work twice.
    assert!(at_ten <= 2 * at_five, "{described}");
    // Today's numbers, so a change shows in the diff: 31 statements per
    // added text.
    assert_eq!((at_five, at_ten), (237, 392), "{described}");
    // And two write transactions per added text: the profile write's
    // started marker, and the event with its receipt.
    let writes = (
        five.write_transaction_count(),
        ten.write_transaction_count(),
    );
    assert_eq!(writes, (14, 24), "{described}");
}

/// Marks the account's push connection healthy, so worker passes leave
/// heartbeats and sync to it.
fn connect_push(core: &Core) {
    core.push_health
        .lock()
        .unwrap()
        .insert("one".into(), Arc::new(AtomicBool::new(true)));
}

/// Runs the account's worker passes for `seconds` of virtual time, as its
/// worker loop would with nothing waking it, and returns each pass's store
/// work. Only the schedule's clock is virtual: work that checks the wall
/// clock, such as a retry delay, sees almost no time pass.
async fn worker_passes(core: &Arc<Core>, seconds: u64) -> Vec<StoreCounts> {
    // The first pass would otherwise start the one-time repair of older
    // messages, whose reads aren't an idle account's work.
    core.compressed_field_repairs.lock().unwrap().insert(
        "one".into(),
        super::super::compressed_field_repair::RepairState::Settled,
    );
    let start = Instant::now();
    let elapsed = std::sync::atomic::AtomicU64::new(0);
    let now = || start + Duration::from_secs(elapsed.load(Ordering::Relaxed));
    let mut schedule = super::super::worker_loop::WorkerSchedule::new(core, "one");
    let mut passes = Vec::new();
    while elapsed.load(Ordering::Relaxed) < seconds {
        let before = core.store.counts();
        let pass = core.worker_pass("one", &mut schedule, &now);
        assert!(tokio::time::timeout(DEADLINE, pass).await.unwrap());
        passes.push(core.store.counts().since(&before));
        elapsed.fetch_add(schedule.delay, Ordering::Relaxed);
    }
    passes
}

/// Each pass's statements, with the labels of the first pass that differs
/// from the one before it.
fn describe_passes(passes: &[StoreCounts]) -> String {
    let counts: Vec<u64> = passes.iter().map(StoreCounts::statement_count).collect();
    let changed = passes.windows(2).position(|pair| pair[0] != pair[1]);
    let detail = changed.map_or(String::new(), |index| {
        let (a, b) = (&passes[index], &passes[index + 1]);
        format!(
            "; pass {index}: {}; pass {}: {}",
            a.describe(),
            index + 1,
            b.describe()
        )
    });
    format!("statements per pass {counts:?}{detail}")
}

/// Every pass opens nothing and writes nothing, and all passes do the same
/// work, the first included: the fixture leaves nothing for it to settle.
#[track_caller]
fn assert_passes_repeat_without_writes(passes: &[StoreCounts]) {
    for (index, pass) in passes.iter().enumerate() {
        let described = pass.describe();
        assert!(pass.opens.is_empty(), "pass {index} opened: {described}");
        let writes = pass.transactions.len();
        assert_eq!(writes, 0, "pass {index} ran a transaction: {described}");
    }
    let described = describe_passes(passes);
    assert!(
        passes.windows(2).all(|pair| pair[0] == pair[1]),
        "every pass does the same work: {described}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_hour_of_worker_passes_opens_and_writes_nothing() {
    let (_directory, core) = sync_fixture();
    connect_push(&core);
    let passes = worker_passes(&core, 3600).await;
    // A healthy push connection leaves heartbeats to it, so the loop
    // ticks every five seconds and none of the ticks is a heartbeat.
    assert_eq!(passes.len(), 720);
    assert_passes_repeat_without_writes(&passes);
    // Finding (#960): an idle pass should run no statements at all, apart
    // from labelled heartbeats. Today each one reads the store 43 times,
    // mostly runtime notes. Checking the account before each read no longer
    // reads registry.sqlite. Lower this number as those reads go away.
    let described = describe_passes(&passes[..2]);
    assert_eq!(passes[0].statement_count(), 43, "{described}");
}

/// Answers every polling heartbeat with a 30-second interval and nothing
/// to sync.
struct PollingHeartbeat;

impl crate::upstream::Upstream for PollingHeartbeat {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn heartbeat(
        &self,
        _: &mut AccountState,
        _: &[u8],
    ) -> Result<wechat_protocol::wire::Heartbeat> {
        Ok(wechat_protocol::wire::Heartbeat {
            next_interval: 30,
            selector: 0,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_hour_without_push_writes_only_for_heartbeats() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, Arc::new(PollingHeartbeat)).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    // Nothing to catch up, so a heartbeat is not followed by a sync.
    store.put_runtime("one", "history-caught-up", b"1").unwrap();
    let passes = worker_passes(&core, 3600).await;
    // Without push the loop sends a polling heartbeat every 30 seconds, so
    // every pass is a heartbeat and nothing runs between them.
    assert_eq!(passes.len(), 120);
    let described = describe_passes(&passes);
    assert!(
        passes.windows(2).all(|pair| pair[0] == pair[1]),
        "every heartbeat does the same work: {described}"
    );
    let heartbeat = &passes[0];
    let described = heartbeat.describe();
    assert!(heartbeat.opens.is_empty(), "{described}");
    // Saving the network authorization, finishing its publication and the
    // validated generation; checking the saved login reads in a
    // transaction it then drops.
    assert_eq!(heartbeat.write_transaction_count(), 3, "{described}");
    assert_eq!(heartbeat.empty_write_count(), 0, "{described}");
    assert_eq!(heartbeat.rollbacks.values().sum::<u64>(), 1, "{described}");
    // Finding (#960), as for push: 115 statements per heartbeat, mostly
    // runtime reads.
    assert_eq!(heartbeat.statement_count(), 115, "{described}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_command_adds_no_store_work_to_later_worker_passes() {
    let (_held_directory, held) = sync_fixture();
    connect_push(&held);
    // The batch below catches the account up; its one-time contact profile
    // lookup is already done, so no pass runs it.
    held.store
        .put_runtime(
            "one",
            super::super::contact_profile_backfill::DONE_KEY,
            b"1",
        )
        .unwrap();
    // A location the projection can't parse holds its batch (see
    // `each_replay_reports_the_batch_it_left_held`).
    let location = b"<msg><location x='NaN' y='1'/></msg>";
    let command = add(48, "peer", "synthetic_self", location, 47, 105);
    let _ = held.commit_sync_batch("one", batch(1, vec![command]));
    assert_eq!(held.store.pending_sync_count("one").unwrap(), 1);
    let passes = worker_passes(&held, 30).await;
    assert_eq!(passes.len(), 6);
    // The held command is left alone from the first pass on.
    assert_passes_repeat_without_writes(&passes);
    // 27 statements, below the 43 of an idle pass with nothing held,
    // because a pending batch skips publishing the profile checkpoint. Any
    // work on the held command would raise this number. (It is not zero;
    // see the idle test's finding.)
    let described = describe_passes(&passes[..2]);
    assert_eq!(passes[0].statement_count(), 27, "{described}");
}
