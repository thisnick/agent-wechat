//! The Moments sync: the shared sync key, staging, applying, replay and
//! triggers.
use super::*;
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use std::collections::VecDeque;
use std::sync::Mutex;
use wechat_protocol::moments::SYNC_SELECTOR;
use wechat_protocol::protobuf as p;
use wechat_protocol::AccountState;
use wechat_store::EventKind;
use wechat_store::Store;

const BIG: u64 = 1 << 63;
pub(crate) const OWN: &str = "synthetic_self";

/// A test upstream answering Moments requests, recording what it was asked.
#[derive(Default)]
pub(crate) struct MomentsLab {
    pub(crate) syncs: Mutex<VecDeque<SyncReply>>,
    pub(crate) posts: Mutex<BTreeMap<u64, SnsObject>>,
    pub(crate) comment: Mutex<Option<Result<Option<SnsObject>, i32>>>,
    pub(crate) object_op: Mutex<Option<i32>>,
    /// Run once before the next change, or read of pinned posts, is answered.
    pub(crate) before_answer: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Run once before the next single-post read is answered.
    pub(crate) before_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The code a pin is refused with, or `None` to accept it.
    pub(crate) pin: Mutex<Option<i32>>,
    /// The next replies to pinned-posts requests.
    pub(crate) pinned: Mutex<VecDeque<wechat_protocol::moments::PinnedPage>>,
    /// The next replies to album requests.
    pub(crate) albums: Mutex<
        VecDeque<(
            wechat_protocol::moments::UserPage,
            wechat_protocol::moments::PinnedPage,
        )>,
    >,
    pub(crate) asked: Mutex<Vec<MomentsRequest>>,
    /// While set, a sync request waits until it is cleared.
    pub(crate) hold: std::sync::atomic::AtomicBool,
    /// Service codes the next sync requests are refused with.
    pub(crate) sync_refusals: Mutex<VecDeque<i32>>,
    /// While set, a single-post read fails in transport.
    pub(crate) reads_fail: std::sync::atomic::AtomicBool,
}

impl MomentsLab {
    pub(crate) fn asked(&self) -> Vec<MomentsRequest> {
        self.asked.lock().unwrap().clone()
    }
    pub(crate) fn syncs_asked(&self) -> usize {
        self.asked()
            .iter()
            .filter(|r| matches!(r, MomentsRequest::Sync(_)))
            .count()
    }
}

/// Sign out, as far as a request under way can tell.
pub(crate) fn sign_out(core: &Core) {
    core.store
        .put_runtime("one", "logout-epoch", b"later-generation")
        .unwrap();
}

/// Sign out as soon as the request that is answered next gives the account
/// back, and return what `view` reads at that moment. The sleep only orders
/// the two waits for the account: too short a one signs out before the reply
/// is taken, which must store nothing either.
pub(crate) fn sign_out_after_request<T: Send + 'static>(
    core: &Arc<Core>,
    lab: &MomentsLab,
    view: impl Fn(&Core) -> T + Send + Sync + 'static,
) -> tokio::sync::oneshot::Receiver<T> {
    let (seen, at_sign_out) = tokio::sync::oneshot::channel();
    let core = core.clone();
    *lab.before_answer.lock().unwrap() = Some(Box::new(move || {
        let runtime = tokio::runtime::Handle::current();
        let held = runtime.block_on(core.lock_account("one")).unwrap();
        runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let next = async {
                let _held = core.lock_account("one").await.unwrap();
                let now = view(&core);
                sign_out(&core);
                now
            };
            let free = async {
                tokio::task::yield_now().await;
                drop(held);
            };
            let _ = seen.send(tokio::join!(next, free).0);
        });
    }));
    at_sign_out
}

fn rejected(code: i32) -> anyhow::Error {
    wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Moments, code).into()
}

impl crate::upstream::Upstream for MomentsLab {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn moments(&self, _: &mut AccountState, request: &MomentsRequest) -> Result<MomentsReply> {
        self.asked.lock().unwrap().push(request.clone());
        if matches!(
            request,
            MomentsRequest::Comment(_)
                | MomentsRequest::ObjectOp(..)
                | MomentsRequest::Pin(..)
                | MomentsRequest::PinnedPosts(..)
        ) {
            let run = self.before_answer.lock().unwrap().take();
            if let Some(run) = run {
                run();
            }
        }
        if matches!(request, MomentsRequest::ObjectDetail(_)) {
            let run = self.before_read.lock().unwrap().take();
            if let Some(run) = run {
                run();
            }
        }
        match request {
            MomentsRequest::Sync(_) => {
                while self.hold.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                if let Some(code) = self.sync_refusals.lock().unwrap().pop_front() {
                    return Err(rejected(code));
                }
                let reply = self.syncs.lock().unwrap().pop_front().unwrap_or_default();
                Ok(MomentsReply::Sync(reply))
            }
            MomentsRequest::ObjectDetail(_)
                if self.reads_fail.load(std::sync::atomic::Ordering::SeqCst) =>
            {
                anyhow::bail!("connection reset")
            }
            MomentsRequest::ObjectDetail(id) => Ok(MomentsReply::ObjectDetail(
                self.posts.lock().unwrap().get(id).cloned().map(Box::new),
            )),
            MomentsRequest::Comment(_) => match self.comment.lock().unwrap().take() {
                Some(Ok(object)) => Ok(MomentsReply::Comment(object.map(Box::new))),
                Some(Err(code)) => Err(rejected(code)),
                None => anyhow::bail!("connection reset after the request was sent"),
            },
            MomentsRequest::ObjectOp(..) => match *self.object_op.lock().unwrap() {
                None => Ok(MomentsReply::ObjectOp),
                Some(code) => Err(rejected(code)),
            },
            MomentsRequest::Pin(..) => match *self.pin.lock().unwrap() {
                None => Ok(MomentsReply::Pinned),
                Some(code) => Err(rejected(code)),
            },
            MomentsRequest::PinnedPosts(..) => match self.pinned.lock().unwrap().pop_front() {
                Some(page) => Ok(MomentsReply::PinnedPosts(page)),
                None => Err(rejected(-1)),
            },
            MomentsRequest::UserPage(_) => match self.albums.lock().unwrap().pop_front() {
                Some((page, pinned)) => Ok(MomentsReply::UserPage(page, pinned)),
                None => Err(rejected(-1)),
            },
            _ => Err(rejected(-1)),
        }
    }
}

pub(crate) fn login_state() -> AccountState {
    let mut state = crate::runtime::tests::state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
    state.cookie = vec![1; 15];
    state.auto_auth_key = p::message(&[
        p::bytes(1, &p::buffer(b"synthetic-a")),
        p::bytes(2, &p::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    state
}

/// A connected account on `lab`, with its profile's `sns.db`.
pub(crate) fn fixture(lab: Arc<MomentsLab>) -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, lab).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    core.ensure_moments_database("one", &login_state()).unwrap();
    (temporary, core)
}

/// A serialized `micromsg.SyncKey` with these `(key, value)` pairs.
pub(crate) fn key(pairs: &[(u32, u32)]) -> Vec<u8> {
    let mut fields = vec![p::uint(1, pairs.len() as u64)];
    for (k, v) in pairs {
        fields.push(p::bytes(
            2,
            &p::message(&[p::uint(1, u64::from(*k)), p::uint(2, u64::from(*v))]).unwrap(),
        ));
    }
    p::message(&fields).unwrap()
}

fn stored_key(core: &Core) -> Vec<(u32, u32)> {
    wechat_protocol::wire::decode_cursor(&core.cursor("one").unwrap()).unwrap()
}

pub(crate) fn post(id: u64, author: &str) -> SnsObject {
    SnsObject {
        id,
        username: author.into(),
        nickname: "Author".into(),
        create_time: 1_790_000_000,
        object_desc: format!(
            "<TimelineObject><username>{author}</username><contentDesc>post</contentDesc></TimelineObject>"
        )
        .into_bytes(),
        ..Default::default()
    }
}

fn object_bytes(object: &SnsObject) -> Vec<u8> {
    p::message(&[
        p::uint(1, object.id),
        p::bytes(2, object.username.as_bytes()),
        p::uint(4, u64::from(object.create_time)),
        p::bytes(5, &p::buffer(&object.object_desc)),
    ])
    .unwrap()
}

/// An `SnsActionGroup` notice of `kind` on post `id`.
fn group(id: u64, kind: u32, client: &str, comment_id: i32, flag: u32, created: u32) -> Vec<u8> {
    let action = p::message(&[
        p::bytes(1, b"wxid_friend"),
        p::bytes(2, OWN.as_bytes()),
        p::bytes(3, b"Friend"),
        p::uint(5, u64::from(kind)),
        p::uint(7, 1_790_000_100),
        p::bytes(8, b"nice"),
        p::int32(10, comment_id),
        p::uint(15, u64::from(flag)),
    ])
    .unwrap();
    p::message(&[
        p::uint(1, id),
        p::bytes(3, &action),
        p::bytes(5, client.as_bytes()),
        p::uint(6, u64::from(created)),
    ])
    .unwrap()
}

fn item(id: i32, payload: Vec<u8>) -> SyncItem {
    SyncItem { id, payload }
}

fn notices(core: &Core) -> Vec<wechat_profile::MomentNoticeRecord> {
    core.profile_reader_owned("one")
        .unwrap()
        .moment_notices(None, 100, false)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moments_reply_key_merges_into_the_shared_key_and_keeps_newsync_keys() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 100), (2, 50), (3, 7)]))
        .unwrap();
    // The reply raises key 3, lowers key 1 (kept at the larger value) and adds
    // key 201; key 2 is not in the reply and stays.
    lab.syncs.lock().unwrap().push_back(SyncReply {
        key: key(&[(1, 90), (3, 9), (201, 5)]),
        ..Default::default()
    });
    sync_once(&core, true).await.unwrap();
    assert_eq!(stored_key(&core), [(1, 100), (2, 50), (3, 9), (201, 5)]);
    // The request sent the stored key.
    let asked = lab.asked();
    let [MomentsRequest::Sync(sent)] = asked.as_slice() else {
        panic!("one sync expected");
    };
    assert_eq!(sent, &key(&[(1, 100), (2, 50), (3, 7)]));
    // A reply with nothing new writes nothing.
    lab.syncs.lock().unwrap().push_back(SyncReply::default());
    sync_once(&core, true).await.unwrap();
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cold_start_takes_the_reply_key_as_it_is() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    assert!(core.cursor("one").unwrap().is_empty());
    lab.syncs.lock().unwrap().push_back(SyncReply {
        key: key(&[(201, 5)]),
        ..Default::default()
    });
    sync_once(&core, true).await.unwrap();
    assert_eq!(stored_key(&core), [(201, 5)]);
    // The empty key went out as one zero byte, in the protocol crate.
    assert!(matches!(&lab.asked()[0], MomentsRequest::Sync(sent) if sent.is_empty()));
}

#[test]
fn a_newsync_page_staged_meanwhile_is_never_overwritten() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab);
    core.restore_cursor("one", &key(&[(1, 100)])).unwrap();
    let read = core.store.runtime("one", "received-cursor").unwrap();
    // NewSync stages a newer key after the Moments merge read the old one.
    core.restore_cursor("one", &key(&[(1, 120)])).unwrap();
    let merged = core
        .vault
        .seal("one", "received-cursor", &key(&[(1, 100), (201, 5)]))
        .unwrap();
    let error = core
        .store
        .stage_moments_sync("one", "moments-x", b"payload", read.as_deref(), &merged)
        .unwrap_err();
    assert!(codes::MOMENTS_SYNC_KEY_CHANGED.is(&error));
    // Staging again reads the newer key, so both survive.
    core.stage_moments_reply(
        "one",
        &SyncReply {
            key: key(&[(201, 5)]),
            commands: vec![item(999, b"x".to_vec())],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(stored_key(&core), [(1, 120), (201, 5)]);
    // And a NewSync batch merged afterwards keeps the Moments key.
    let next =
        wechat_protocol::wire::apply_cursor(&core.cursor("one").unwrap(), &key(&[(1, 130)]), 0)
            .unwrap();
    assert_eq!(
        wechat_protocol::wire::decode_cursor(&next).unwrap(),
        [(1, 130), (201, 5)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_staged_before_a_crash_is_applied_after_it_and_holds_the_checkpoint() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 100)])).unwrap();
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    let reply = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 2, "client-1", 12, 0, 1_790_000_000),
        )],
        key: key(&[(201, 5)]),
        ..Default::default()
    };
    // Staged, then the daemon stops before applying it.
    core.stage_moments_reply("one", &reply).unwrap();
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 1);
    assert!(notices(&core).is_empty());
    // The checkpoint does not publish a key whose Moments commands are not in
    // the profile.
    core.publish_profile_checkpoint("one").unwrap();
    assert!(core
        .store
        .runtime("one", "projected-cursor")
        .unwrap()
        .is_none());
    // After the restart the staged reply is applied, once.
    core.apply_staged_moments("one").await.unwrap();
    core.apply_staged_moments("one").await.unwrap();
    let stored = notices(&core);
    assert_eq!(stored.len(), 1);
    assert_eq!((stored[0].feed_id, stored[0].comment_id), (BIG + 1, 12));
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
    let projected = core
        .store
        .runtime("one", "projected-cursor")
        .unwrap()
        .unwrap();
    let projected = core
        .vault
        .open_record("one", "projected-cursor", &projected)
        .unwrap();
    assert_eq!(
        wechat_protocol::wire::decode_cursor(&projected).unwrap(),
        [(1, 100), (201, 5)]
    );
    // The post was read once with the single-post request and stored.
    let reads = lab
        .asked()
        .iter()
        .filter(|r| matches!(r, MomentsRequest::ObjectDetail(_)))
        .count();
    assert_eq!(reads, 1);
    assert!(core
        .profile_reader_owned("one")
        .unwrap()
        .moment(BIG + 1)
        .unwrap()
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reply_is_applied_as_the_official_client_applies_it() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    for id in [BIG + 1, BIG + 2] {
        lab.posts.lock().unwrap().insert(id, post(id, OWN));
    }
    // BIG + 3 cannot be read: its notices are left out.
    let mut own_post = post(BIG + 10, OWN);
    own_post.create_time = 1_790_000_900;
    let mut friend_old = post(BIG + 11, "wxid_friend");
    friend_old.create_time = 1_790_000_100;
    let mut friend_new = post(BIG + 12, "wxid_friend");
    friend_new.create_time = 1_790_000_500;
    let advert = group(BIG + 1, 7, "ad", 0, 0, 1);
    let reply = SyncReply {
        commands: vec![
            item(SYNC_CMD_OBJECT, object_bytes(&own_post)),
            item(SYNC_CMD_OBJECT, object_bytes(&friend_new)),
            item(SYNC_CMD_OBJECT, object_bytes(&friend_old)),
            item(
                SYNC_CMD_ACTION_GROUP,
                group(BIG + 2, 1, "like", 0, MOMENT_COMMENT_FLAG_MUTED, 20),
            ),
            item(
                SYNC_CMD_ACTION_GROUP,
                group(BIG + 1, 2, "comment", 12, 0, 10),
            ),
            item(
                SYNC_CMD_ACTION_GROUP,
                group(BIG + 3, 2, "unread-post", 13, 0, 5),
            ),
            item(SYNC_CMD_ACTION_GROUP, advert.clone()),
            item(77, b"unknown".to_vec()),
        ],
        key: key(&[(201, 5)]),
        ..Default::default()
    };
    core.stage_moments_reply("one", &reply).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    let stored = notices(&core);
    let clients: Vec<_> = stored.iter().map(|n| (n.kind, n.is_unread)).collect();
    // Newest first: the like (muted, so read) and the comment; nothing for
    // the post that could not be read or the advertisement.
    assert_eq!(clients, [(1, false), (2, true)]);
    // Each readable post was read once; the muted one is listed.
    let reads: Vec<_> = lab
        .asked()
        .into_iter()
        .filter_map(|r| match r {
            MomentsRequest::ObjectDetail(id) => Some(id),
            _ => None,
        })
        .collect();
    // In post creation order of the notices: 5 (BIG+3), 10 (BIG+1), 20 (BIG+2).
    assert_eq!(reads, [BIG + 3, BIG + 1, BIG + 2]);
    // The advertisement and the unknown command are kept as skipped.
    assert!(core.store.pending_moments_sync("one").unwrap().is_empty());
    let batch = format!(
        "moments-{:x}",
        Sha256::digest(serde_json::to_vec(&reply).unwrap())
    );
    let skipped: Vec<_> = ["6", "7"]
        .iter()
        .map(|index| {
            let receipt = format!("moments:{batch}:{index}");
            (
                core.store
                    .runtime("one", &format!("skipped-control:{receipt}"))
                    .unwrap()
                    .is_some(),
                core.store
                    .runtime("one", &format!("sync-control:{receipt}"))
                    .unwrap()
                    .is_some(),
            )
        })
        .collect();
    assert_eq!(skipped, [(true, true), (true, true)]);
}

#[test]
fn the_red_dot_row_takes_the_newest_post_another_account_wrote() {
    let mut own_post = post(BIG + 10, OWN);
    own_post.create_time = 900;
    let mut old = post(BIG + 11, "wxid_friend");
    old.create_time = 100;
    let mut new = post(BIG + 12, "wxid_other");
    new.create_time = 500;
    let mut tie = post(BIG + 13, "wxid_friend");
    tie.create_time = 500;
    let Some((
        position,
        post_id,
        MomentSyncWrite::TopItem {
            tid,
            username,
            create_time,
        },
        author_name,
    )) = newest_friend_post(&[own_post.clone(), old, new, tie], OWN)
    else {
        panic!("a top item expected");
    };
    // The first of equal times wins, as the official strict comparison does.
    assert_eq!(
        (
            position,
            post_id,
            tid,
            username.as_str(),
            create_time,
            author_name.as_deref()
        ),
        (2, BIG + 12, BIG + 12, "wxid_other", 500, Some("Author"))
    );
    assert!(newest_friend_post(&[own_post], OWN).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deletions_unlist_the_post_and_mark_the_comment_notices() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    let first = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 2, "c", 12, 0, 1),
        )],
        ..Default::default()
    };
    core.stage_moments_reply("one", &first).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    assert_eq!(notices(&core).len(), 1);
    // The post is also listed in the feed.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    let row = wechat_profile::stage_moment(&moments_view::object_input(&post(BIG + 1, OWN)), true)
        .unwrap();
    wechat_profile::apply_moments_page(
        &location,
        &keys,
        &MomentTimeline::Feed,
        0,
        &[row],
        &options,
    )
    .unwrap();
    let listed = |core: &Core| {
        core.profile_reader_owned("one")
            .unwrap()
            .moments(&MomentTimeline::Feed, None, 10)
            .unwrap()
            .len()
    };
    assert_eq!(listed(&core), 1);
    let second = SyncReply {
        commands: vec![
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 9, "d", 12, 0, 1)),
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 11, "e", 0, 0, 1)),
        ],
        ..Default::default()
    };
    core.stage_moments_reply("one", &second).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    assert!(notices(&core).is_empty());
    // The post leaves the feed; its row stays, as the official client leaves it.
    assert_eq!(listed(&core), 0);
    assert!(core
        .profile_reader_owned("one")
        .unwrap()
        .moment(BIG + 1)
        .unwrap()
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_and_its_deletion_in_one_reply_end_deleted_also_when_applied_again() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    // Notices without client IDs: a comment, its deletion and a like.
    let reply = SyncReply {
        commands: vec![
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 2, "", 12, 0, 1)),
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 9, "", 12, 0, 1)),
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 1, "", 0, 0, 1)),
        ],
        ..Default::default()
    };
    let kinds = |core: &Core| notices(core).iter().map(|n| n.kind).collect::<Vec<_>>();
    core.apply_moments_reply("one", "replayed", reply.clone())
        .await
        .unwrap();
    assert_eq!(kinds(&core), [1]);
    // Applied again, as after a restart before the reply was retired: the
    // comment stays deleted and the like is not added twice.
    core.apply_moments_reply("one", "replayed", reply)
        .await
        .unwrap();
    assert_eq!(kinds(&core), [1]);
}

/// The `data` of each event of `kind` on the account's event log, in order.
fn events_of(core: &Core, kind: EventKind) -> Vec<serde_json::Value> {
    let events = core.store.events("one", 0, 200).unwrap();
    events
        .into_iter()
        .filter(|e| e.kind == kind.as_str())
        .map(|e| e.data)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_notices_are_announced_once_as_the_list_shows_them() {
    const MOMENT_NOTICE_COMMITTED: EventKind = EventKind::MomentNoticeCommitted;
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    let reply = SyncReply {
        commands: vec![
            item(
                SYNC_CMD_ACTION_GROUP,
                group(BIG + 1, 2, "comment", 12, 0, 1),
            ),
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 1, "like", 0, 0, 2)),
        ],
        ..Default::default()
    };
    core.stage_moments_reply("one", &reply).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    let announced: Vec<crate::MomentNotice> = events_of(&core, MOMENT_NOTICE_COMMITTED)
        .into_iter()
        .map(|data| serde_json::from_value(data).unwrap())
        .collect();
    // Each event carries the notice as the notice list returns it.
    let listed = core
        .moment_notices(
            "one",
            crate::MomentNoticeQuery::new(None, None, false).unwrap(),
        )
        .await
        .unwrap();
    let view = |n: &crate::MomentNotice| serde_json::to_value(n).unwrap();
    let mut expected: Vec<_> = listed.items.iter().map(view).collect();
    expected.reverse();
    assert_eq!(announced.iter().map(view).collect::<Vec<_>>(), expected);
    let comment = &announced[0];
    assert_eq!(comment.kind, crate::MomentNoticeKind::Comment);
    assert_eq!(comment.moment_id, (BIG + 1).to_string());
    assert_eq!(comment.comment_id.as_deref(), Some("12"));
    assert_eq!(
        (comment.from.as_str(), comment.text.as_str()),
        ("wxid_friend", "nice")
    );
    // Applied again, as after a restart before the reply was retired: nothing
    // is announced twice.
    core.apply_moments_reply("one", "replayed", reply)
        .await
        .unwrap();
    assert_eq!(events_of(&core, MOMENT_NOTICE_COMMITTED).len(), 2);
}

/// The notices announced as `moment_notice.committed`, in order.
fn committed(core: &Core) -> Vec<crate::MomentNotice> {
    let kind = EventKind::MomentNoticeCommitted;
    events_of(core, kind)
        .into_iter()
        .map(|data| serde_json::from_value(data).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_stored_before_a_stop_is_announced_on_replay_even_when_its_post_is_gone() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let reply = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 2, "comment", 12, 0, 1),
        )],
        ..Default::default()
    };
    // The notice reaches the profile, then the daemon stops before its event
    // is appended.
    let staged = SnsActionGroup::decode(&reply.commands[0].payload).unwrap();
    let write = notice_write(&staged, OWN);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", INTENT).unwrap();
    wechat_profile::apply_moments_sync(&location, &keys, &[write], &options).unwrap();
    assert!(committed(&core).is_empty());
    // After the restart the post can no longer be read (the lab has no such
    // post), so the reply writes nothing, but the stored notice is announced.
    core.apply_moments_reply("one", "replayed", reply.clone())
        .await
        .unwrap();
    let announced = committed(&core);
    assert_eq!(announced.len(), 1);
    assert_eq!(announced[0].id, notices(&core)[0].local_id.to_string());
    // Applied again, nothing more.
    core.apply_moments_reply("one", "replayed", reply)
        .await
        .unwrap();
    assert_eq!(committed(&core).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_comment_announces_its_notice_removed_once() {
    const MOMENT_NOTICE_REMOVED: EventKind = EventKind::MomentNoticeRemoved;
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    let first = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 2, "c", 12, 0, 1),
        )],
        ..Default::default()
    };
    core.stage_moments_reply("one", &first).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    let id = committed(&core)[0].id.clone();
    let second = SyncReply {
        commands: vec![item(
            SYNC_CMD_ACTION_GROUP,
            group(BIG + 1, 9, "d", 12, 0, 1),
        )],
        ..Default::default()
    };
    core.apply_moments_reply("one", "second", second.clone())
        .await
        .unwrap();
    core.apply_moments_reply("one", "second", second)
        .await
        .unwrap();
    let removed: Vec<crate::MomentNoticeRemoved> = events_of(&core, MOMENT_NOTICE_REMOVED)
        .into_iter()
        .map(|data| serde_json::from_value(data).unwrap())
        .collect();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].id, id);
    assert_eq!(removed[0].moment_id, (BIG + 1).to_string());
    assert_eq!(removed[0].comment_id.as_deref(), Some("12"));
    assert!(notices(&core).is_empty());
}

/// Whether a receipt's raw bytes and skip label are both kept.
fn kept_as_skipped(core: &Core, receipt: &str) -> bool {
    let runtime = |key: String| core.store.runtime("one", &key).unwrap().is_some();
    runtime(format!("sync-control:{receipt}")) && runtime(format!("skipped-control:{receipt}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_the_profile_refuses_for_good_is_skipped_and_the_rest_applied() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 100)])).unwrap();
    lab.posts
        .lock()
        .unwrap()
        .insert(BIG + 1, post(BIG + 1, OWN));
    // A comment at the protocol's text limit: it decodes, but its action
    // bytes are over what the profile stores in a notice.
    let action = p::message(&[
        p::bytes(1, b"wxid_friend"),
        p::bytes(2, OWN.as_bytes()),
        p::uint(5, 2),
        p::bytes(8, &vec![b'a'; 1024 * 1024]),
        p::int32(10, 13),
    ])
    .unwrap();
    let oversized = p::message(&[
        p::uint(1, BIG + 1),
        p::bytes(3, &action),
        p::bytes(5, b"big"),
    ])
    .unwrap();
    let reply = SyncReply {
        commands: vec![
            item(SYNC_CMD_ACTION_GROUP, group(BIG + 1, 2, "ok", 12, 0, 1)),
            item(SYNC_CMD_ACTION_GROUP, oversized),
        ],
        key: key(&[(201, 5)]),
        ..Default::default()
    };
    core.stage_moments_reply("one", &reply).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    // The other notice is in, the reply is retired and the checkpoint moves.
    let stored = notices(&core);
    assert_eq!(
        stored.iter().map(|n| n.comment_id).collect::<Vec<_>>(),
        [12]
    );
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
    assert!(core
        .store
        .runtime("one", "projected-cursor")
        .unwrap()
        .is_some());
    let batch = format!(
        "moments-{:x}",
        Sha256::digest(serde_json::to_vec(&reply).unwrap())
    );
    assert!(kept_as_skipped(&core, &format!("moments:{batch}:1")));
    assert!(!kept_as_skipped(&core, &format!("moments:{batch}:0")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_staged_reply_that_cannot_be_read_back_is_kept_and_retired() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let sealed = core
        .vault
        .seal("one", "apply:moments-unreadable", b"not a staged reply")
        .unwrap();
    core.store
        .stage_moments_sync("one", "moments-unreadable", &sealed, None, &[])
        .unwrap();
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 1);
    core.apply_staged_moments("one").await.unwrap();
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
    assert!(kept_as_skipped(&core, "moments:moments-unreadable"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn triggers_while_a_sync_runs_fold_into_one_more_run() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 1)])).unwrap();
    lab.hold.store(true, std::sync::atomic::Ordering::SeqCst);
    core.request_moments_sync("one", true);
    // Wait for the first request to reach WeChat.
    while lab.syncs_asked() == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    for _ in 0..5 {
        core.request_moments_sync("one", true);
    }
    lab.hold.store(false, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..400 {
        let idle = core
            .moments
            .lock()
            .unwrap()
            .sync_runs
            .get("one")
            .is_some_and(|run| !run.running);
        if idle {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    // One request for the first trigger and one for all that came meanwhile;
    // no request repeats for a continue flag.
    assert_eq!(lab.syncs_asked(), 2);
}

#[test]
fn a_newsync_reply_asking_for_moments_starts_nothing_without_a_runtime() {
    // Outside a Tokio runtime nothing is spawned; message sync is unchanged.
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    let batch = wechat_protocol::wire::SyncBatch {
        code: 0,
        flags: SYNC_SELECTOR,
        cursor: key(&[(1, 2)]),
        commands: vec![],
        continuation: false,
    };
    assert!(batch.requests_moments_sync());
    core.commit_sync_batch("one", batch).unwrap();
    assert_eq!(stored_key(&core), [(1, 2)]);
    assert_eq!(lab.syncs_asked(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transport_failure_while_applying_keeps_the_reply_staged() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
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
    // The post cannot be read for a network failure: nothing is dropped, the
    // reply stays staged and the checkpoint keeps waiting.
    lab.reads_fail
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let error = core.apply_staged_moments("one").await.unwrap_err();
    assert!(codes::MOMENTS_REQUEST_FAILED.is(&error), "{error:#}");
    assert_eq!(core.store.pending_moments_sync("one").unwrap().len(), 1);
    assert!(notices(&core).is_empty());
    // Once WeChat answers, the same reply is applied.
    lab.reads_fail
        .store(false, std::sync::atomic::Ordering::SeqCst);
    core.apply_staged_moments("one").await.unwrap();
    assert_eq!(notices(&core).len(), 1);
    assert!(core.store.pending_moments_sync("one").unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_sync_leaves_the_key_and_the_next_trigger_syncs_again() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab.clone());
    core.restore_cursor("one", &key(&[(1, 100)])).unwrap();
    lab.sync_refusals.lock().unwrap().push_back(-2006);
    let error = sync_once(&core, true).await.unwrap_err();
    assert!(codes::MOMENTS_REJECTED.is_in(&error), "{error:#}");
    assert_eq!(stored_key(&core), [(1, 100)]);
    assert_eq!(core.store.pending_sync_count("one").unwrap(), 0);
    // Nothing is left behind that stops the next trigger.
    lab.syncs.lock().unwrap().push_back(SyncReply {
        key: key(&[(201, 5)]),
        ..Default::default()
    });
    sync_once(&core, true).await.unwrap();
    assert_eq!(lab.syncs_asked(), 2);
    assert_eq!(stored_key(&core), [(1, 100), (201, 5)]);
}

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

/// Apply what is staged, then, with `request`, run one sync and apply its
/// reply, as one run of the Moments sync does.
async fn sync_once(core: &Arc<Core>, request: bool) -> Result<()> {
    core.apply_staged_moments("one").await?;
    if request {
        core.moments_sync_and_apply("one").await?;
    }
    Ok(())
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn friend_top_item_announces_moment_feed_updated_once_and_respects_read_state() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab);
    let mut friend_post = post(BIG + 10, "wxid_friend");
    friend_post.nickname = "Alice".into();
    friend_post.create_time = 1_790_000_500;
    let payload = p::message(&[
        p::uint(1, friend_post.id),
        p::bytes(2, friend_post.username.as_bytes()),
        p::bytes(3, friend_post.nickname.as_bytes()),
        p::uint(4, u64::from(friend_post.create_time)),
        p::bytes(5, &p::buffer(&friend_post.object_desc)),
    ])
    .unwrap();
    let own_post = post(BIG + 11, OWN);
    let reply = SyncReply {
        commands: vec![
            item(SYNC_CMD_OBJECT, payload.clone()),
            item(SYNC_CMD_OBJECT, object_bytes(&own_post)),
        ],
        ..Default::default()
    };

    // First delivery announces moment_feed.updated once and marks status unread.
    core.apply_moments_reply("one", "b1", reply.clone())
        .await
        .unwrap();
    let updated: Vec<crate::MomentFeedUpdatedEvent> =
        events_of(&core, EventKind::MomentFeedUpdated)
            .into_iter()
            .map(|data| serde_json::from_value(data).unwrap())
            .collect();
    assert_eq!(
        updated,
        vec![crate::MomentFeedUpdatedEvent {
            latest_moment_id: (BIG + 10).to_string(),
            author: "wxid_friend".into(),
            author_name: Some("Alice".into()),
            created_at: 1_790_000_500,
        }]
    );
    let status = core.moments_status("one").await.unwrap();
    assert_eq!(
        status.feed,
        Some(crate::MomentFeedIndicator {
            has_unread: true,
            latest_moment_id: (BIG + 10).to_string(),
            author: "wxid_friend".into(),
            created_at: 1_790_000_500,
            last_read_at: None,
        })
    );

    // Server re-delivering the exact same CmdId 45 (e.g. during a later CmdId 46 sync)
    // does NOT emit a duplicate moment_feed.updated event.
    core.apply_moments_reply("one", "b2", reply).await.unwrap();
    assert_eq!(events_of(&core, EventKind::MomentFeedUpdated).len(), 1);

    // Mark feed read locally: clears indicator and emits moment_feed.read once.
    let read = core.mark_moments_read("one", None).await.unwrap();
    assert_eq!(
        read,
        crate::MomentFeedRead {
            cleared: true,
            up_to: Some(1_790_000_500),
            remote_sync: crate::MomentFeedReadSyncState::NotSupported,
        }
    );
    let repeat = core.mark_moments_read("one", None).await.unwrap();
    assert!(!repeat.cleared);
    let read_events: Vec<crate::MomentFeedReadEvent> = events_of(&core, EventKind::MomentFeedRead)
        .into_iter()
        .map(|data| serde_json::from_value(data).unwrap())
        .collect();
    assert_eq!(
        read_events,
        vec![crate::MomentFeedReadEvent {
            origin: crate::MomentFeedReadOrigin::Local,
            up_to: Some(1_790_000_500),
            cleared: true,
        }]
    );

    // An older/equal post arriving after mark-read stays read and emits nothing.
    let mut old_post = post(BIG + 12, "wxid_friend2");
    old_post.create_time = 1_790_000_450;
    core.apply_moments_reply(
        "one",
        "b3",
        SyncReply {
            commands: vec![item(SYNC_CMD_OBJECT, object_bytes(&old_post))],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(events_of(&core, EventKind::MomentFeedUpdated).len(), 1);

    // A newer post after mark-read emits a fresh moment_feed.updated event.
    let mut newer_post = post(BIG + 13, "wxid_friend2");
    newer_post.create_time = 1_790_000_600;
    core.apply_moments_reply(
        "one",
        "b4",
        SyncReply {
            commands: vec![item(SYNC_CMD_OBJECT, object_bytes(&newer_post))],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(events_of(&core, EventKind::MomentFeedUpdated).len(), 2);
}

fn object_bytes_full(object: &SnsObject) -> Vec<u8> {
    let mut fields = vec![
        p::uint(1, object.id),
        p::bytes(2, object.username.as_bytes()),
        p::uint(4, u64::from(object.create_time)),
        p::bytes(5, &p::buffer(&object.object_desc)),
    ];
    if !object.nickname.is_empty() {
        fields.push(p::bytes(3, object.nickname.as_bytes()));
    }
    if object.no_change != 0 {
        fields.push(p::uint(17, u64::from(object.no_change)));
    }
    if object.delete_flag != 0 {
        fields.push(p::uint(25, u64::from(object.delete_flag)));
    }
    p::message(&fields).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_self_posts_emit_moment_published_sorted_deduped_and_filtered() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab);

    let mut late = post(BIG + 30, OWN);
    late.nickname = "Owner".into();
    late.create_time = 1_790_000_800;
    let mut tie_first = post(BIG + 31, OWN);
    tie_first.nickname = String::new();
    tie_first.create_time = 1_790_000_500;
    // Empty/unparseable object_desc falls back to protobuf username.
    tie_first.object_desc = Vec::new();
    let mut tie_second = post(BIG + 32, OWN);
    tie_second.nickname = "Owner".into();
    tie_second.create_time = 1_790_000_500;

    // Cover-photo update (contentStyle 7) must be skipped.
    let mut cover = post(BIG + 33, OWN);
    cover.create_time = 1_790_000_900;
    cover.object_desc = format!(
        "<TimelineObject><username>{OWN}</username><ContentObject>\
         <contentStyle>7</contentStyle></ContentObject></TimelineObject>"
    )
    .into_bytes();

    // Post with local deletion receipt must be skipped.
    let mut deleted_receipt = post(BIG + 34, OWN);
    deleted_receipt.create_time = 1_790_000_700;
    core.store
        .put_runtime(
            "one",
            &format!("moment-deleted:{}", BIG + 34),
            br#"{"deletedAt":1790000750,"createTime":1790000700}"#,
        )
        .unwrap();

    // Posts with delete_flag != 0, no_change != 0, or same-reply DeletePost must be skipped.
    let mut flagged_deleted = post(BIG + 35, OWN);
    flagged_deleted.delete_flag = 1;
    let mut unchanged = post(BIG + 37, OWN);
    unchanged.no_change = 1;
    let mut deleted_same_reply = post(BIG + 38, OWN);
    deleted_same_reply.create_time = 1_790_000_750;

    // Friend post updates SnsTopItem_1 and emits moment_feed.updated, not moment.published.
    let mut friend = post(BIG + 36, "wxid_friend");
    friend.nickname = "Alice".into();
    friend.create_time = 1_790_000_600;

    let reply = SyncReply {
        commands: vec![
            item(SYNC_CMD_OBJECT, object_bytes_full(&late)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&tie_first)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&tie_second)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&cover)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&deleted_receipt)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&flagged_deleted)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&unchanged)),
            item(SYNC_CMD_OBJECT, object_bytes_full(&deleted_same_reply)),
            item(
                SYNC_CMD_ACTION_GROUP,
                group(BIG + 38, 11, "del-same-reply", 0, 0, 1_790_000_750),
            ),
            item(SYNC_CMD_OBJECT, object_bytes_full(&friend)),
        ],
        ..Default::default()
    };

    core.apply_moments_reply("one", "self-b1", reply.clone())
        .await
        .unwrap();

    let raw_events = events_of(&core, EventKind::MomentPublished);
    assert_eq!(raw_events.len(), 3);
    // Remote events omit `operationId` completely on the wire.
    for data in &raw_events {
        assert!(
            !data.as_object().unwrap().contains_key("operationId"),
            "remote moment.published must omit operationId: {data}"
        );
    }
    let published: Vec<crate::MomentPublishedEvent> = raw_events
        .into_iter()
        .map(|data| serde_json::from_value(data).unwrap())
        .collect();
    assert_eq!(
        published,
        vec![
            crate::MomentPublishedEvent {
                moment_id: (BIG + 31).to_string(),
                author: OWN.into(),
                author_name: None,
                created_at: 1_790_000_500,
                origin: crate::MomentPublishedOrigin::Remote,
                operation_id: None,
            },
            crate::MomentPublishedEvent {
                moment_id: (BIG + 32).to_string(),
                author: OWN.into(),
                author_name: Some("Owner".into()),
                created_at: 1_790_000_500,
                origin: crate::MomentPublishedOrigin::Remote,
                operation_id: None,
            },
            crate::MomentPublishedEvent {
                moment_id: (BIG + 30).to_string(),
                author: OWN.into(),
                author_name: Some("Owner".into()),
                created_at: 1_790_000_800,
                origin: crate::MomentPublishedOrigin::Remote,
                operation_id: None,
            },
        ]
    );

    // SnsTopItem_1 and moment_feed.updated remain strictly friend-only.
    let status = core.moments_status("one").await.unwrap();
    assert_eq!(
        status.feed,
        Some(crate::MomentFeedIndicator {
            has_unread: true,
            latest_moment_id: (BIG + 36).to_string(),
            author: "wxid_friend".into(),
            created_at: 1_790_000_600,
            last_read_at: None,
        })
    );
    assert_eq!(events_of(&core, EventKind::MomentFeedUpdated).len(), 1);

    // Replaying the same reply emits no duplicate moment.published events.
    core.apply_moments_reply("one", "self-b2", reply)
        .await
        .unwrap();
    assert_eq!(events_of(&core, EventKind::MomentPublished).len(), 3);
}

#[test]
fn self_published_and_newest_friend_skip_zero_id_unchanged_deleted_and_empty_author() {
    let zero_id = post(0, OWN);
    let mut unchanged_own = post(BIG + 50, OWN);
    unchanged_own.no_change = 1;
    let mut empty_xml_own = post(BIG + 51, OWN);
    empty_xml_own.object_desc = b"<TimelineObject><username></username></TimelineObject>".to_vec();
    let mut empty_both = post(BIG + 52, "");
    empty_both.object_desc = b"<TimelineObject><username></username></TimelineObject>".to_vec();
    let deleted_set = std::collections::BTreeSet::new();
    let own_matched = crate::moments_feed_status::self_published_posts(
        &[zero_id.clone(), unchanged_own.clone()],
        OWN,
        &deleted_set,
    );
    assert!(own_matched.is_empty());
    // None of these can leak into the friend-only top-item indicator.
    assert!(newest_friend_post(&[unchanged_own, empty_xml_own, empty_both], OWN).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn self_only_sync_reply_leaves_feed_status_and_moment_feed_updated_empty() {
    let lab = Arc::new(MomentsLab::default());
    let (_temporary, core) = fixture(lab);
    let mut own = post(BIG + 40, OWN);
    own.create_time = 1_790_000_900;
    let reply = SyncReply {
        commands: vec![item(SYNC_CMD_OBJECT, object_bytes_full(&own))],
        ..Default::default()
    };
    core.apply_moments_reply("one", "self-only", reply)
        .await
        .unwrap();
    assert_eq!(core.moments_status("one").await.unwrap().feed, None);
    assert!(events_of(&core, EventKind::MomentFeedUpdated).is_empty());
    assert_eq!(events_of(&core, EventKind::MomentPublished).len(), 1);
}
