//! Moments syncs asked for while messages catch up: kept until the last page,
//! after a failed drain, and when applying a page or a staged reply fails.
use super::tests::*;
use super::*;
use wechat_protocol::moments::SYNC_SELECTOR;
use wechat_protocol::protobuf as p;
use wechat_protocol::AccountState;

/// Commit a NewSync page with this key value, continue flag and whether more
/// pages follow, as the sync loops do on a blocking thread.
async fn commit_page(core: &Arc<Core>, value: u32, flags: u32, continuation: bool) {
    let core = core.clone();
    tokio::task::spawn_blocking(move || {
        let batch = wechat_protocol::wire::SyncBatch {
            code: 0,
            flags,
            cursor: key(&[(1, value)]),
            commands: vec![],
            continuation,
        };
        core.commit_sync_batch("one", batch).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moments_sync_asked_for_during_a_catch_up_runs_after_its_last_page() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 1)])).unwrap();
    let state = |core: &Core| {
        let memory = core.moments.lock().unwrap();
        let run = memory.sync_runs.get("one").unwrap();
        (run.running, run.deferred, run.newsync_continuing)
    };
    // A page that asks for a Moments sync while more pages follow starts
    // nothing.
    commit_page(&core, 2, 1 | SYNC_SELECTOR, true).await;
    assert_eq!(state(&core), (false, true, true));
    // A Moments sync started by another trigger between the pages sends
    // nothing and waits too.
    sync_once(&core, true).await.unwrap();
    assert_eq!(lab.syncs_asked(), 0);
    // The last page starts it.
    commit_page(&core, 3, 0, false).await;
    for _ in 0..400 {
        if lab.syncs_asked() == 1 && !state(&core).0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(lab.syncs_asked(), 1);
    assert_eq!(state(&core), (false, false, false));
    // It sent the key the last page left.
    let asked = lab.asked();
    assert!(matches!(&asked[0], MomentsRequest::Sync(sent) if sent == &key(&[(1, 3)])));
}

/// A push connection whose message sync always fails.
struct FailingPush;
impl crate::upstream::PushConnection for FailingPush {
    fn sync(
        &mut self,
        _: &mut AccountState,
        _: &[u8],
        _: u32,
    ) -> Result<wechat_protocol::wire::SyncBatch> {
        anyhow::bail!("connection reset")
    }
    fn heartbeat(
        &mut self,
        _: &mut AccountState,
        _: &[u8],
    ) -> Result<wechat_protocol::wire::Heartbeat> {
        anyhow::bail!("unexpected heartbeat")
    }
    fn poll(
        &mut self,
        _: std::time::Duration,
    ) -> Result<Option<wechat_protocol::push::Notification>> {
        anyhow::bail!("unexpected poll")
    }
}

/// Wait until `count` Moments syncs were sent and no run is going.
async fn wait_for_syncs(lab: &MomentsLab, core: &Core, count: usize) {
    for _ in 0..400 {
        let idle = core
            .moments
            .lock()
            .unwrap()
            .sync_runs
            .get("one")
            .is_none_or(|run| !run.running);
        if idle && lab.syncs_asked() == count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("{} Moments syncs, expected {count}", lab.syncs_asked());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moments_bit_is_kept_when_the_message_drain_fails() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 1)])).unwrap();
    let fence = core.session_fence("one").unwrap();
    let both = 1 | SYNC_SELECTOR;
    let beat = wechat_protocol::wire::Heartbeat {
        next_interval: 30,
        selector: both,
    };
    let drained = core
        .on_push_heartbeat("one", Box::new(FailingPush), &fence, &beat)
        .await;
    assert!(drained.is_err());
    wait_for_syncs(&lab, &core, 1).await;
    let notice = wechat_protocol::push::Notification {
        command: wechat_protocol::push::SYNC_NOTIFY_COMMAND,
        selector: both,
    };
    let drained = core
        .on_push_notice("one", Box::new(FailingPush), &fence, notice)
        .await;
    assert!(drained.is_err());
    wait_for_syncs(&lab, &core, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_whose_staged_replies_fail_waits_for_the_next_trigger() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 1)])).unwrap();
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    let reply = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 2, "c", 12, 0, 1),
        )],
        key: key(&[(201, 5)]),
        ..Default::default()
    };
    core.stage_moments_reply("one", &reply).unwrap();
    // Applying the staged reply fails in transport: nothing is sent, and the
    // request is kept rather than tried again at once.
    let reads = std::sync::atomic::Ordering::SeqCst;
    lab.reads_fail.store(true, reads);
    core.request_moments_sync("one", true);
    wait_for_syncs(&lab, &core, 0).await;
    assert!(core.moments.lock().unwrap().sync_runs["one"].request);
    // A later trigger that only asks to apply also sends the kept request.
    lab.reads_fail.store(false, reads);
    core.request_moments_sync("one", false);
    wait_for_syncs(&lab, &core, 1).await;
    assert_eq!(notices(&core).len(), 1);
}

/// A text message from a contact, which projection writes to the profile.
fn text(id: u32) -> wechat_protocol::wire::SyncCommand {
    wechat_protocol::wire::SyncCommand {
        id: 5,
        payload: p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, b"peer")),
            p::bytes(3, &p::bytes(1, OWN.as_bytes())),
            p::uint(4, 1),
            p::bytes(5, &p::bytes(1, b"Text")),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(b"")),
            p::uint(9, u64::from(id)),
            p::bytes(10, b"<msgsource/>"),
            p::uint(12, u64::from(id)),
            p::uint(13, 9),
        ])
        .unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_last_page_asking_for_moments_keeps_it_when_applying_the_page_fails() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 1)])).unwrap();
    // A last page whose continue flag asks for a Moments sync, applied in two
    // chunks; applying it stops between them.
    let failed = {
        let core = core.clone();
        tokio::task::spawn_blocking(move || {
            let batch = wechat_protocol::wire::SyncBatch {
                code: 0,
                flags: 1 | SYNC_SELECTOR,
                cursor: key(&[(1, 2)]),
                commands: (1..=12).map(text).collect(),
                continuation: false,
            };
            let mut stop = || -> anyhow::Result<()> { anyhow::bail!("writer stopped") };
            let stop: &mut dyn FnMut() -> anyhow::Result<()> = &mut stop;
            core.commit_sync_batch_with_yield("one", batch, Some(stop))
                .is_err()
        })
        .await
        .unwrap()
    };
    assert!(failed);
    assert_eq!(lab.syncs_asked(), 0);
    // The next last page starts it.
    commit_page(&core, 3, 0, false).await;
    wait_for_syncs(&lab, &core, 1).await;
}
