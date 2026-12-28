//! The order in which waiting downloads start. Each test holds both of the account's places
//! while it fills the line, then frees one, so downloads run one at a time.
use super::super::concurrency_tests::{
    fixture, queue_download_plan, release, wait_for_job, PausedDownloads,
};
use super::*;
use crate::media::DownloadPlan;
use serde_json::json;
use std::time::Duration;
use wechat_protocol::media::{MediaDescriptor, MediaQuality};
use MediaView::{Open, Screen};

fn picture(name: &str) -> Picture {
    Picture {
        chat: name[..1].into(),
        message: "message".into(),
        item: Some(name.into()),
    }
}
struct Line {
    _tmp: tempfile::TempDir,
    core: Arc<Core>,
    upstream: Arc<PausedDownloads>,
    started: std::sync::mpsc::Receiver<String>,
    places: Vec<DownloadPermit>,
}
impl Line {
    async fn new() -> Self {
        let (tmp, core, upstream, started) = fixture();
        release(&upstream);
        let mut places = vec![];
        for _ in 0..2 {
            places.push(core.download_permit("one").await.unwrap());
        }
        Self {
            _tmp: tmp,
            core,
            upstream,
            started,
            places,
        }
    }
    /// A standard copy, or a thumbnail when `thumbnail`, in line behind the others.
    async fn wait(&self, n: usize, thumbnail: bool) {
        let job = self.store(n, thumbnail);
        self.core.spawn_media_worker("one", &job);
        self.until_waiting(&job).await;
    }
    fn store(&self, n: usize, thumbnail: bool) -> String {
        let (variant, quality) = if thumbnail {
            ("thumbnail", MediaQuality::Thumbnail)
        } else {
            ("standard", MediaQuality::Standard)
        };
        let descriptor = MediaDescriptor {
            file_id: n.to_string(),
            aes_key: vec![1; 16],
            quality,
            expected_bytes: None,
            expected_md5: None,
            strict_size: false,
            expires_at: None,
        };
        queue_download_plan(
            &self.core,
            n,
            "image",
            variant,
            DownloadPlan::Cdn { descriptor },
        )
    }
    async fn until_waiting(&self, job: &str) {
        for _ in 0..200 {
            if self.waiting().iter().any(|waiting| waiting == job) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{job} never joined the line");
    }
    fn waiting(&self) -> Vec<String> {
        self.core.download_queue.with("one", |queue| {
            let jobs = queue.waiting.iter();
            jobs.map(|waiting| waiting.job.clone()).collect()
        })
    }
    /// Someone sees copy `n` of a picture, named by its chat and a digit, such as `a1`.
    fn see(&self, n: usize, name: &str, thumbnail: bool, view: MediaView) {
        let job = format!("download-{n}");
        let queue = &self.core.download_queue;
        queue.with("one", |queue| {
            queue.see(&job, picture(name), thumbnail, view)
        });
    }
    fn free_a_place(&mut self) {
        drop(self.places.pop().unwrap());
    }
    /// The next `count` downloads to start, by number.
    fn started(&self, count: usize) -> Vec<usize> {
        let next = || self.started.recv_timeout(Duration::from_secs(10));
        (0..count)
            .map(|_| next().unwrap().parse().unwrap())
            .collect()
    }
    fn is_empty(&self) -> bool {
        self.core.download_queue.0.lock().unwrap().is_empty()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_nobody_looks_at_keep_their_order_and_repeats_add_nothing() {
    let mut line = Line::new().await;
    for n in 0..4 {
        line.wait(n, n == 2).await;
    }
    // A repeated request, or signing in again, starts another worker for a waiting job.
    for n in [3, 1, 3] {
        let job = format!("download-{n}");
        let worker = line.core.clone().run_media_worker("one", &job);
        tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .expect("a second worker leaves at once")
            .unwrap();
    }
    assert_eq!(line.waiting().len(), 4);
    line.free_a_place();
    assert_eq!(line.started(4), [0, 1, 2, 3]);
    for n in 0..4 {
        let state = wait_for_job(&line.core, &format!("download-{n}")).await;
        assert_eq!(state, "available");
    }
    assert_eq!(line.upstream.downloads(), 4);
    assert!(line.is_empty());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_on_screen_start_first_with_thumbnails_ahead_and_the_latest_leading() {
    let mut line = Line::new().await;
    for n in 0..7 {
        line.wait(n, n == 6 || n == 5).await;
    }
    line.see(5, "a1", true, Screen);
    line.see(1, "a1", false, Screen);
    line.see(6, "a2", true, Screen);
    line.see(4, "a2", false, Screen);
    line.free_a_place();
    assert_eq!(line.started(7), [6, 5, 4, 1, 0, 2, 3]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flipping_starts_the_open_picture_then_the_others_as_last_seen() {
    let mut line = Line::new().await;
    for n in 0..6 {
        line.wait(n, false).await;
    }
    line.see(1, "a1", false, Screen);
    for (n, name) in [(2, "a2"), (3, "a3"), (4, "a4")] {
        line.see(n, name, false, Open);
        // The film strip asks after the picture was opened, for that one and its neighbours.
        line.see(n, name, false, Screen);
        line.see(5, "a5", false, Screen);
    }
    line.free_a_place();
    assert_eq!(line.started(6), [4, 5, 3, 2, 0, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_opened_in_several_chats_start_from_the_chat_open_now() {
    let mut line = Line::new().await;
    // Jobs 0 to 2 are the chats' opened pictures, 3 to 5 others on screen there.
    for n in 0..6 {
        line.wait(n, false).await;
    }
    for (n, chat) in ["a", "b", "c"].into_iter().enumerate() {
        line.see(n + 3, &format!("{chat}2"), false, Screen);
        line.see(n, &format!("{chat}1"), false, Open);
    }
    // Waiting longest, a1 also gets the place kept for that. Nothing is left out.
    let mut order = vec![];
    line.core.download_queue.with("one", |queue| {
        let mut seen: Vec<_> = queue.seen.iter().collect();
        seen.sort_by_key(|(_, seen)| std::cmp::Reverse((queue.nearness(seen), seen.at)));
        order.extend(seen.into_iter().map(|(job, _)| job.clone()));
    });
    let expected = [2, 5, 1, 0, 4, 3].map(|n| format!("download-{n}"));
    assert_eq!(order, expected);
    // Back in the first chat, its picture is opened again.
    line.see(0, "a1", false, Open);
    line.free_a_place();
    assert_eq!(line.started(6), [0, 3, 2, 1, 5, 4]);
}

#[test]
fn a_picture_opened_earlier_stays_so_and_closes_with_its_chat() {
    let mut queue = AccountQueue::default();
    queue.see("a1", picture("a1"), false, Open);
    assert!(queue.nearness(&queue.seen["a1"]) == Nearness::OpenNow);
    // Leaving the chat closes the picture, and coming back doesn't open it again.
    queue.see("b1", picture("b1"), false, Screen);
    assert!(queue.nearness(&queue.seen["a1"]) == Nearness::OpenedInOtherChat);
    queue.see("a1", picture("a1"), false, Screen);
    assert!(queue.nearness(&queue.seen["a1"]) == Nearness::ThisChat);
    assert!(queue.nearness(&queue.seen["b1"]) == Nearness::OtherChat);
    queue.see("b1", picture("b1"), false, Screen);
    assert!(queue.nearness(&queue.seen["a1"]) == Nearness::OpenedInOtherChat);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steady_browsing_does_not_hold_up_the_longest_waiting() {
    let mut line = Line::new().await;
    for n in 0..12 {
        line.wait(n, false).await;
    }
    // 1 was seen in a chat left behind. 0 is a file or voice note nobody looks at.
    line.see(1, "a1", false, Screen);
    for n in 2..12 {
        line.see(n, &format!("b{n}"), false, Screen);
    }
    line.free_a_place();
    assert_eq!(line.started(12), [11, 10, 9, 8, 0, 7, 6, 5, 4, 1, 3, 2]);
}

#[test]
fn the_open_picture_keeps_its_turn_and_the_longest_waiting_follows() {
    let mut queue = AccountQueue::default();
    let jobs: Vec<_> = (0..9).map(|n| n.to_string()).collect();
    for job in &jobs {
        let (turn, _) = tokio::sync::oneshot::channel();
        let job = job.clone();
        queue.waiting.push(Waiting { job, turn });
    }
    // Six pictures opened one after the other, each as a place comes up.
    for job in &jobs[1..7] {
        queue.see(job, picture(&format!("a{job}")), false, Open);
        let at = queue.next().unwrap();
        assert_eq!(&queue.take(at).job, job);
    }
    queue.see("8", picture("a8"), false, Screen);
    let at = queue.next().unwrap();
    assert_eq!(queue.take(at).job, "0");
    let at = queue.next().unwrap();
    assert_eq!(queue.take(at).job, "8");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_users_of_the_places_keep_their_turn() {
    let mut line = Line::new().await;
    line.wait(0, false).await;
    // Repeated workers must not take more places ahead of the avatar or Moments read below.
    for _ in 0..3 {
        line.core.spawn_media_worker("one", "download-0");
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let core = line.core.clone();
    let other = tokio::spawn(async move { core.download_permit("one").await.unwrap() });
    tokio::time::sleep(Duration::from_millis(100)).await;
    line.wait(1, false).await;
    line.wait(2, false).await;
    line.see(2, "a1", false, Open);
    line.free_a_place();
    let place = tokio::time::timeout(Duration::from_secs(10), other)
        .await
        .unwrap()
        .unwrap();
    // One place came before the other user's, and the opened picture took it.
    assert_eq!(line.started(1), [2]);
    assert!(line.started.try_recv().is_err());
    drop(place);
    assert_eq!(line.started(2), [0, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_opened_while_a_place_waits_for_the_account_starts_next() {
    let mut line = Line::new().await;
    for n in 0..3 {
        line.wait(n, false).await;
    }
    let account = line.core.lock_account("one").await.unwrap();
    line.free_a_place();
    tokio::time::sleep(Duration::from_millis(200)).await;
    line.see(2, "a1", false, Open);
    drop(account);
    assert_eq!(line.started(3), [2, 0, 1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_and_failed_downloads_leave_the_others_running() {
    let mut line = Line::new().await;
    for n in 0..4 {
        line.wait(n, n == 3).await;
    }
    line.see(2, "a1", false, Open);
    line.see(3, "a2", true, Screen);
    line.core.cancel_media_job("one", "download-2").unwrap();
    // 3 fails in the place that 0 or 1 waited for.
    let refused = MediaQuality::Thumbnail;
    line.upstream.refusals.lock().unwrap().push(refused);
    line.free_a_place();
    let mut states = vec![];
    for n in 0..4 {
        states.push(wait_for_job(&line.core, &format!("download-{n}")).await);
    }
    assert_eq!(states, ["available", "available", "cancelled", "failed"]);
    assert_eq!(line.started(3), [3, 0, 1]);
    assert!(line.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_place_that_never_comes_ends_one_wait() {
    let line = Line::new().await;
    let queue = &line.core.download_queue;
    let mut first = queue.join("one", "first").unwrap();
    let mut second = queue.join("one", "second").unwrap();
    queue.give_up("one", "second");
    assert!(second.try_recv().is_err());
    assert_eq!(line.waiting(), ["first"]);
    // The place second waited for is lost too, but another download already ended that wait.
    queue.give_up("one", "second");
    assert!(first.try_recv().is_err());
    assert!(line.is_empty());
    assert!(line.core.download_turn("missing", "job").await.is_err());
    assert!(line.is_empty());
}

/// Jobs left waiting by a stop: only the store knows them, and nobody is looking.
#[tokio::test]
async fn downloads_left_by_a_restart_all_run_in_the_order_they_were_created() {
    let mut line = Line::new().await;
    for n in 0..4 {
        line.store(n, n == 3);
    }
    assert_eq!(line.core.resume_media_jobs().unwrap(), 4);
    line.until_waiting("download-3").await;
    line.free_a_place();
    for n in 0..4 {
        let state = wait_for_job(&line.core, &format!("download-{n}")).await;
        assert_eq!(state, "available");
    }
    assert_eq!(line.started(4), [0, 1, 2, 3]);
}

/// Store one received photo with a thumbnail and a standard copy.
fn insert_photo(tmp: &tempfile::TempDir) -> String {
    use md5::Digest;
    let path = tmp.path().join("account/db_storage/message/message_0.db");
    let db = rusqlite::Connection::open(path).unwrap();
    let password = [42u8; 32];
    let set = unsafe { rusqlite::ffi::sqlite3_key(db.handle(), password.as_ptr().cast(), 32) };
    assert_eq!(set, 0);
    let table = format!("Msg_{:x}", md5::Md5::digest(b"friend"));
    db.execute_batch(&format!(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;
         INSERT INTO Name2Id(rowid,user_name,is_session)VALUES(1,'friend',1);
         CREATE TABLE {table}(local_id INTEGER PRIMARY KEY,server_id INTEGER,local_type INTEGER,
           create_time INTEGER,real_sender_id INTEGER,message_content TEXT,source TEXT,
           WCDB_CT_message_content INTEGER,WCDB_CT_source INTEGER)"
    ))
    .unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let xml = format!(
        "<msg><img aeskey='{key}' cdnmidimgurl='100' length='100' cdnthumburl='200' cdnthumbaeskey='{key}'/></msg>"
    );
    db.execute(
        &format!("INSERT INTO {table} VALUES(1,7,3,1,1,?1,'',0,0)"),
        [xml],
    )
    .unwrap();
    crate::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table,
        local_id: "1".into(),
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_request_that_says_someone_is_looking_moves_a_download_up() {
    let mut line = Line::new().await;
    let message = insert_photo(&line._tmp);
    line.wait(0, false).await;
    let request = |quality| MediaTransferRequest {
        message_id: message.clone(),
        asset_id: None,
        quality,
    };
    let media = line.core.media("one");
    // The daemon's own download and a request from a bot or the CLI wait their turn.
    let automatic = {
        let _guard = line.core.lock_account("one").await.unwrap();
        let asset = line.core.media_assets("one", &message).unwrap();
        let asset = asset
            .into_iter()
            .find(|asset| asset.variant == MediaVariant::Thumbnail)
            .unwrap();
        let mut own = request(MediaVariant::Thumbnail);
        own.asset_id = Some(asset.id.clone());
        let pending = serde_json::to_vec(&json!({"request": own, "attempts": 0})).unwrap();
        let generation = line.core.ownership_generation.as_bytes();
        for (key, value) in [
            ("desired", &b"connected"[..]),
            ("validated-generation", generation),
            ("received-media:photo", &pending),
        ] {
            line.core.store.put_runtime("one", key, value).unwrap();
        }
        assert_eq!(line.core.admit_received_media("one").unwrap(), 1);
        line.core
            .media_asset("one", &asset.id)
            .unwrap()
            .job_id
            .unwrap()
    };
    line.until_waiting(&automatic).await;
    let thumbnail = media.transfer(request(MediaVariant::Thumbnail), None);
    assert_eq!(thumbnail.await.unwrap().id, automatic);
    let seen = |line: &Line| {
        line.core
            .download_queue
            .with("one", |queue| queue.seen.len())
    };
    assert_eq!(seen(&line), 0);
    line.wait(1, false).await;
    // Opening the picture asks for a copy already in line, which moves up without a second job.
    let opened = media.transfer(request(MediaVariant::Thumbnail), Some(Open));
    assert_eq!(opened.await.unwrap().id, automatic);
    let standard = media.transfer(request(MediaVariant::Standard), Some(Open));
    line.until_waiting(&standard.await.unwrap().id).await;
    line.free_a_place();
    assert_eq!(line.started(4), [200, 100, 0, 1]);
    assert_eq!(line.upstream.downloads(), 4);
    // A copy that has arrived has nothing to wait for.
    let done = media.transfer(request(MediaVariant::Thumbnail), Some(Open));
    assert_eq!(done.await.unwrap().state, "available");
    assert_eq!(seen(&line), 0);
}

/// The UI's copy of a job's state can be behind. Seeing a picture must not run a download again
/// that has failed, or one that fails slowly would keep taking a place; pressing Retry does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeing_a_picture_whose_download_failed_does_not_run_it_again() {
    let mut line = Line::new().await;
    let message = insert_photo(&line._tmp);
    line.upstream
        .refusals
        .lock()
        .unwrap()
        .push(MediaQuality::Standard);
    let assets = line.core.media_assets("one", &message).unwrap();
    let asset = assets
        .into_iter()
        .find(|asset| asset.variant == MediaVariant::Standard);
    let request = MediaTransferRequest {
        message_id: message.clone(),
        asset_id: Some(asset.unwrap().id),
        quality: MediaVariant::Standard,
    };
    let media = line.core.media("one");
    let first = media.transfer(request.clone(), Some(Screen)).await.unwrap();
    line.free_a_place();
    assert_eq!(wait_for_job(&line.core, &first.id).await, "failed");
    for view in [Screen, Open] {
        let again = media.transfer(request.clone(), Some(view)).await.unwrap();
        assert_eq!(
            (again.id, again.state.as_str()),
            (first.id.clone(), "failed")
        );
    }
    assert_eq!(line.upstream.downloads(), 1);
    let retried = media.transfer(request, None).await.unwrap();
    assert_ne!(retried.id, first.id);
    assert_eq!(wait_for_job(&line.core, &retried.id).await, "available");
}

#[test]
fn what_is_seen_in_one_account_changes_nothing_in_another() {
    let queue = DownloadQueue::default();
    let mut waits = vec![];
    for account in ["one", "two"] {
        for job in ["first", "second", "third"] {
            waits.push(queue.join(account, job).unwrap());
        }
    }
    for (account, job) in [("one", "third"), ("two", "second")] {
        queue.with(account, |queue| queue.see(job, picture("a1"), false, Open));
    }
    let next = |account: &str| {
        queue.with(account, |queue| {
            let at = queue.next().unwrap();
            queue.take(at).job
        })
    };
    assert_eq!([next("one"), next("one")], ["third", "first"]);
    assert_eq!([next("two"), next("two")], ["second", "first"]);
}
