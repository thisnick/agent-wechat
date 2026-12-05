//! A sync backlog is applied in chunks, and the account lock is taken again
//! between chunks so reads and other work can run in between (#537). Each test
//! drives a production entry point and counts the yields by caller.
use super::*;
use crate::account_lock::{describe_acquisitions, Caller};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

const CHUNKS: usize = 3;

/// A batch of `chunks` full replay chunks.
fn backlog(chunks: usize) -> SyncBatch {
    batch(1, text_commands(100, chunks * SYNC_REPLAY_CHUNK_SIZE))
}

/// An upstream whose short-link sync returns one batch.
struct OneSync(Mutex<Option<SyncBatch>>);
impl crate::upstream::Upstream for OneSync {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn sync(&self, _: &mut AccountState, _: &[u8]) -> Result<SyncBatch> {
        self.0
            .lock()
            .unwrap()
            .take()
            .context("unexpected second sync")
    }
}

/// A push connection whose catch-up sync returns one batch.
struct OnePush(Option<SyncBatch>);
impl crate::upstream::PushConnection for OnePush {
    fn sync(&mut self, _: &mut AccountState, _: &[u8], _: u32) -> Result<SyncBatch> {
        self.0.take().context("unexpected second sync")
    }
    fn heartbeat(
        &mut self,
        _: &mut AccountState,
        _: &[u8],
    ) -> Result<wechat_protocol::wire::Heartbeat> {
        bail!("unexpected heartbeat")
    }
    fn poll(&mut self, _: Duration) -> Result<Option<wechat_protocol::push::Notification>> {
        bail!("unexpected poll")
    }
}

/// The sync fixture with `upstream` in place of the native one.
fn fixture_with(upstream: Arc<dyn crate::upstream::Upstream>) -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, upstream).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    (directory, core)
}

/// The caller `yield_sync_writer` counts its acquisition under, found by
/// calling it once.
async fn yield_sync_writer_caller(core: &Arc<Core>) -> Caller {
    let guard = core.lock_account("one").await.unwrap();
    let before = core.account_lock_acquisitions();
    let writer = core.clone();
    blocking(move || {
        let mut permit = AccountNetworkPermit {
            guard: Some(guard),
            runtime: tokio::runtime::Handle::current(),
        };
        let fence = writer.session_fence("one")?;
        writer.yield_sync_writer("one", &mut permit, &fence, Some(b"connected"))
    })
    .await
    .unwrap();
    let taken = core.account_lock_acquisitions_since(&before);
    assert_eq!(taken.len(), 1, "{}", describe_acquisitions(&taken));
    *taken.keys().next().unwrap()
}

/// `caller` took the account lock exactly `expected` times.
fn assert_taken(taken: &BTreeMap<Caller, u64>, caller: Caller, expected: usize, what: &str) {
    assert_eq!(
        taken.get(caller).copied().unwrap_or_default(),
        expected as u64,
        "{what} with {CHUNKS} chunks: yields at {caller}; all acquisitions: {}",
        describe_acquisitions(taken)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_sync_takes_the_account_lock_again_between_backlog_chunks() {
    let upstream = Arc::new(OneSync(Mutex::new(Some(backlog(CHUNKS)))));
    let (_directory, core) = fixture_with(upstream);
    let before = core.account_lock_acquisitions();
    let result = core.sync("one").await.unwrap();
    assert_eq!(
        result["projection"]["projectedCommands"],
        CHUNKS * SYNC_REPLAY_CHUNK_SIZE
    );
    let taken = core.account_lock_acquisitions_since(&before);
    let yields = yield_sync_writer_caller(&core).await;
    assert_taken(&taken, yields, CHUNKS - 1, "manual sync");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_recovery_takes_the_account_lock_again_between_backlog_chunks() {
    let (_directory, core) = fixture();
    stage(&core, "backlog", &backlog(CHUNKS));
    let before = core.account_lock_acquisitions();
    let result = core.recover_projection_online("one").await.unwrap();
    assert_eq!(result["projectedCommands"], CHUNKS * SYNC_REPLAY_CHUNK_SIZE);
    let taken = core.account_lock_acquisitions_since(&before);
    let yields = yield_sync_writer_caller(&core).await;
    assert_taken(&taken, yields, CHUNKS - 1, "online recovery");
}

/// Account lock acquisitions by caller while a push catch-up applies a
/// backlog of `chunks` chunks on a new account.
async fn push_catchup(chunks: usize) -> BTreeMap<Caller, u64> {
    let (_directory, core) = fixture();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let fence = core.session_fence("one").unwrap();
    let before = core.account_lock_acquisitions();
    let connection = Box::new(OnePush(Some(backlog(chunks))));
    core.drain_push_sync("one", connection, &fence, 6, "catchup")
        .await
        .unwrap();
    assert_eq!(committed_events(&core), chunks * SYNC_REPLAY_CHUNK_SIZE);
    core.account_lock_acquisitions_since(&before)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_catchup_takes_the_account_lock_again_between_backlog_chunks() {
    // Push yields through its own closure rather than `yield_sync_writer`, so
    // compare with a one-chunk backlog: only the yield may take the lock more
    // often, once per chunk after the first.
    let single = push_catchup(1).await;
    let several = push_catchup(CHUNKS).await;
    let callers: BTreeSet<Caller> = single.keys().chain(several.keys()).copied().collect();
    let count = |counts: &BTreeMap<Caller, u64>, caller| {
        i64::try_from(counts.get(caller).copied().unwrap_or_default()).unwrap()
    };
    let extra: Vec<(Caller, i64)> = callers
        .into_iter()
        .map(|caller| (caller, count(&several, caller) - count(&single, caller)))
        .filter(|(_, difference)| *difference != 0)
        .collect();
    let described = format!(
        "one chunk: {}; {CHUNKS} chunks: {}",
        describe_acquisitions(&single),
        describe_acquisitions(&several)
    );
    let [(caller, difference)] = extra[..] else {
        panic!("expected one caller to take the lock more often: {described}");
    };
    assert_eq!(difference, CHUNKS as i64 - 1, "{caller}: {described}");
    assert!(caller.file().ends_with("push.rs"), "{caller}: {described}");
}
