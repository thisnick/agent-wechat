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
    core.commit_sync_batch("one", batch(1, vec![first]), "fixture", "fixture")
        .unwrap();
    let before = core.store.counts();
    let text = add(1, "peer", "synthetic_self", b"Counted text", 101, 101);
    core.commit_sync_batch("one", batch(2, vec![text]), "fixture", "fixture")
        .unwrap();
    let work = core.store.counts().since(&before);
    assert_cost(&work, 0, 10);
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
