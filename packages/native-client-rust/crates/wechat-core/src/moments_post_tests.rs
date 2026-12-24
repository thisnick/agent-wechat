//! Posting and deleting through a test upstream that answers Moments
//! requests and records them.
use super::*;
use crate::moments_post_types::{MomentContent, MomentPostRequest, MomentVisibility};
use crate::moments_upstream::{MomentsReply, MomentsRequest};
use std::sync::Mutex;
use wechat_protocol::moments::ObjectOp;
use wechat_store::{MomentPostOutcome, MomentPostPhase, Store};

const BIG: u64 = 1 << 63;
const NEW_POST: u64 = BIG + 77;
const SELF: &str = "wxid_self";

/// How the test server answers a post or a deletion.
#[derive(Clone, Copy, Default, PartialEq)]
enum Answer {
    #[default]
    Accept,
    Refuse,
    Lose,
}

/// How the test server answers a read of one post (CGI 210).
#[derive(Clone, Copy, Default, PartialEq)]
enum Detail {
    /// No such post.
    #[default]
    Missing,
    /// Refused with this code.
    Refuse(i32),
    /// The account's own post, with this `DeleteFlag`.
    Return(u32),
}

#[derive(Default)]
struct Server {
    post: Mutex<Answer>,
    delete: Mutex<Answer>,
    upload: Mutex<Answer>,
    detail: Mutex<Detail>,
    /// Set: the CDN answers uploads with this HTTP status.
    upload_status: Mutex<Option<u16>>,
    /// Set: the host can't open the connection an upload needs.
    upload_unsupported: Mutex<bool>,
    /// Refuse: an album read fails.
    album: Mutex<Answer>,
    asked: Mutex<Vec<MomentsRequest>>,
    uploads: Mutex<Vec<wechat_protocol::moments::SnsUpload>>,
    /// The post as the server stored it, which the feed then returns.
    posted: Mutex<Option<SnsObject>>,
    /// Set: the account signs out (a new logout epoch) while WeChat accepts
    /// the next post or deletion.
    sign_out_on_accept: Mutex<Option<Arc<Store>>>,
    /// The cover addresses fetched, and the bytes each fetch returns (none:
    /// the fetch fails).
    covers: Mutex<Vec<String>>,
    cover_bytes: Mutex<Option<Vec<u8>>>,
}

impl Server {
    fn accepted(&self) {
        if let Some(store) = self.sign_out_on_accept.lock().unwrap().take() {
            store
                .put_runtime("one", "logout-epoch", b"signed out")
                .unwrap();
        }
    }
}

fn object(id: u64, author: &str, text: &str) -> SnsObject {
    object_with(id, author, text, &PostContent::Text)
}

/// A post object as the server returns it, with media IDs above the post's.
fn object_with(id: u64, author: &str, text: &str, content: &PostContent) -> SnsObject {
    let (style, kind, media): (u32, u32, Vec<PostMedia>) = match content {
        PostContent::Photos(photos) => (1, 2, photos.clone()),
        PostContent::Video(video) => (15, 6, vec![video.clone()]),
        _ => (2, 0, vec![]),
    };
    let media: String = media
        .iter()
        .enumerate()
        .map(|(index, item)| {
            format!(
                "<media><id>{}</id><type>{kind}</type><url type=\"1\">{}</url>\
                 <thumb type=\"1\">{}</thumb><size width=\"{}\" height=\"{}\" totalSize=\"{}\"/></media>",
                id + 1 + index as u64,
                item.url,
                item.thumb_url,
                item.width,
                item.height,
                item.total_size
            )
        })
        .collect();
    let xml = format!(
        "<TimelineObject><id>{id}</id><username>{author}</username><createTime>1790000000</createTime>\
         <contentDesc>{text}</contentDesc><ContentObject><contentStyle>{style}</contentStyle>\
         <mediaList>{media}</mediaList></ContentObject></TimelineObject>"
    );
    SnsObject {
        id,
        username: author.into(),
        create_time: 1_790_000_000,
        object_desc: xml.into_bytes(),
        ..Default::default()
    }
}

fn refused() -> anyhow::Error {
    wechat_protocol::ServiceRejected::new(wechat_protocol::Service::Moments, 201).into()
}

/// Moments upload routes read from a synthetic `getcdndns` reply with the
/// chat and Moments groups.
fn cdn() -> wechat_protocol::moments::SnsCdnRoutes {
    use wechat_protocol::protobuf as p;
    let group = [
        p::uint(1, 1),
        p::uint(2, 7),
        p::bytes(6, &p::bytes(1, b"1.1.1.1")),
        p::bytes(8, &p::buffer(b"synthetic-auth")),
    ]
    .concat();
    let reply = [
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, &group),
        p::bytes(3, &group),
    ]
    .concat();
    wechat_protocol::moments::decode_sns_cdn_routes(&reply, &login_state()).unwrap()
}

impl crate::upstream::Upstream for Server {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn moments(&self, _: &mut AccountState, request: &MomentsRequest) -> Result<MomentsReply> {
        self.asked.lock().unwrap().push(request.clone());
        match request {
            MomentsRequest::Post(post) => match *self.post.lock().unwrap() {
                Answer::Accept => {
                    self.accepted();
                    let stored = object_with(NEW_POST, SELF, "posted text", &post.object.content);
                    *self.posted.lock().unwrap() = Some(stored.clone());
                    Ok(MomentsReply::Posted(Box::new(stored)))
                }
                Answer::Refuse => Err(refused()),
                Answer::Lose => bail!("reply lost"),
            },
            MomentsRequest::ObjectOp(_, ObjectOp::Delete) => match *self.delete.lock().unwrap() {
                Answer::Accept => {
                    self.accepted();
                    Ok(MomentsReply::ObjectOp)
                }
                Answer::Refuse => Err(refused()),
                Answer::Lose => bail!("reply lost"),
            },
            // The feed's first page holds the new post once it is accepted.
            MomentsRequest::Timeline(_) => Ok(MomentsReply::Timeline(
                wechat_protocol::moments::TimelinePage {
                    objects: self.posted.lock().unwrap().clone().into_iter().collect(),
                    ..Default::default()
                },
            )),
            MomentsRequest::UserPage(_) if *self.album.lock().unwrap() == Answer::Refuse => {
                Err(refused())
            }
            MomentsRequest::UserPage(_) => Ok(MomentsReply::UserPage(
                Default::default(),
                Default::default(),
            )),
            MomentsRequest::ObjectDetail(id) => match *self.detail.lock().unwrap() {
                Detail::Missing => Ok(MomentsReply::ObjectDetail(None)),
                Detail::Refuse(code) => Err(wechat_protocol::ServiceRejected::new(
                    wechat_protocol::Service::Moments,
                    code,
                )
                .into()),
                Detail::Return(delete_flag) => {
                    let mut stored = object(*id, SELF, "mine");
                    stored.delete_flag = delete_flag;
                    Ok(MomentsReply::ObjectDetail(Some(Box::new(stored))))
                }
            },
            MomentsRequest::CdnRoutes => Ok(MomentsReply::CdnRoutes(Box::new(cdn()))),
            // Posting and deleting send no sync, reaction or pin.
            MomentsRequest::Sync(_)
            | MomentsRequest::Comment(_)
            | MomentsRequest::ObjectOp(..)
            | MomentsRequest::Pin(..)
            | MomentsRequest::PinnedPosts(..) => {
                bail!("unexpected Moments request")
            }
        }
    }
    fn download_moment_cover(&self, address: &str) -> Result<Vec<u8>> {
        self.covers.lock().unwrap().push(address.to_owned());
        self.cover_bytes
            .lock()
            .unwrap()
            .clone()
            .context("cover fetch failed")
    }
    fn moments_upload(
        &self,
        _: &wechat_protocol::moments::SnsCdnRoutes,
        upload: &wechat_protocol::moments::SnsUpload,
    ) -> Result<wechat_protocol::moments::SnsUploaded> {
        let index = {
            let mut uploads = self.uploads.lock().unwrap();
            uploads.push(upload.clone());
            uploads.len()
        };
        if *self.upload_unsupported.lock().unwrap() {
            let error = anyhow::Error::new(wechat_protocol::moments::SnsCarrierUnsupported::Tls);
            return Err(error.context(wechat_protocol::NativeRequestNotSubmitted));
        }
        if let Some(status) = *self.upload_status.lock().unwrap() {
            let error = anyhow::Error::new(wechat_protocol::CdnHttpStatus { status });
            return Err(error.context("Moments upload failed"));
        }
        match *self.upload.lock().unwrap() {
            Answer::Accept => Ok(wechat_protocol::moments::SnsUploaded {
                url: format!("http://mmsns.example.qpic.cn/mmsns/item{index}/0"),
                thumb_url: format!("http://mmsns.example.qpic.cn/mmsns/item{index}/150"),
                md5: crate::media::hex_string(&wechat_protocol::crypto::md5(&upload.data)),
                total_size: upload.data.len() as u64,
            }),
            Answer::Refuse => Err(wechat_protocol::ServiceRejected::new(
                wechat_protocol::Service::CdnUpload,
                -5_103_059,
            )
            .into()),
            Answer::Lose => bail!("upload reply lost"),
        }
    }
}

fn login_state() -> AccountState {
    let mut state = crate::runtime::tests::state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
    state.own_username = SELF.into();
    state.cookie = vec![1; 15];
    state.auto_auth_key = wechat_protocol::protobuf::message(&[
        wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(b"synthetic-a")),
        wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(b"synthetic-b")),
    ])
    .unwrap();
    state.key_info = vec![4; 180];
    state.database_password = vec![42; 32];
    state
}

/// A connected account this daemon validated, on `server`.
fn fixture(server: Arc<Server>) -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, server).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let sealed = store.runtime("one", "account-state").unwrap().unwrap();
    let generation = format!("{:x}", Sha256::digest(&sealed));
    store
        .put_runtime(
            "one",
            "saved-login-accepted-state-generation",
            generation.as_bytes(),
        )
        .unwrap();
    (temporary, core)
}

fn text(value: &str) -> MomentPostRequest {
    MomentPostRequest {
        content: MomentContent::Text { text: value.into() },
        visibility: Some(MomentVisibility::OnlyMe),
        mentions: vec![],
    }
}

fn posts(server: &Server) -> Vec<PostRequest> {
    server
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            MomentsRequest::Post(post) => Some((**post).clone()),
            _ => None,
        })
        .collect()
}

/// Admit and run one job to its end, as `post_moment` does in the background.
async fn post(core: &Arc<Core>, key: &str, request: MomentPostRequest) -> StoredMomentPost {
    let (job, _) = core.admit_moment_post("one", key, request).unwrap();
    core.run_moment_post("one", &job.operation.id)
        .await
        .unwrap();
    core.store.moment_post("one", &job.operation.id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_post_is_sent_once_and_the_feed_is_read_again() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let job = post(&core, "key-1", text("hello moments")).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    assert_eq!(job.result.remote_outcome, MomentPostOutcome::Accepted);
    assert_eq!(job.result.moment_id, Some(NEW_POST.to_string()));
    assert_eq!(job.result.profile_error, None);
    let sent = posts(&server);
    let [request] = sent.as_slice() else {
        panic!("one post request expected");
    };
    assert_eq!(request.object.username, SELF);
    assert_eq!(request.object.text, "hello moments");
    assert_eq!(request.visibility, PostVisibility::OnlyMe);
    // The client ID is fixed before sending and kept with the job.
    assert_eq!(
        request.client_id,
        post_client_id(request.object.create_time, &PostContent::Text)
    );
    assert_eq!(job.client_id, request.client_id);
    // The feed's first page was read again, without the old first-page hash,
    // and stored the new post.
    let asked = server.asked.lock().unwrap().clone();
    let feed = asked.iter().find_map(|r| match r {
        MomentsRequest::Timeline(t) => Some(t.clone()),
        _ => None,
    });
    let feed = feed.expect("a feed read after the post");
    assert_eq!((feed.max_id, feed.first_page_md5.as_str()), (0, ""));
    let stored = core
        .moment("one", &NEW_POST.to_string(), false)
        .await
        .unwrap();
    assert_eq!(stored.text, "posted text");
    // Running the job again sends nothing.
    core.run_moment_post("one", &job.operation.id)
        .await
        .unwrap();
    assert_eq!(posts(&server).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_key_returns_the_same_job_and_another_body_conflicts() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let first = core
        .post_moment("one", Some("key"), text("one"))
        .await
        .unwrap();
    let again = core
        .post_moment("one", Some("key"), text("one"))
        .await
        .unwrap();
    assert_eq!(first.id, again.id);
    let error = core
        .post_moment("one", Some("key"), text("two"))
        .await
        .err()
        .unwrap();
    assert!(codes::IDEMPOTENCY_CONFLICT.is(&error), "{error:#}");
    // The background job ends; only one post was sent.
    for _ in 0..200 {
        if core
            .store
            .moment_post("one", &first.id)
            .unwrap()
            .phase
            .finished()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        core.store.moment_post("one", &first.id).unwrap().phase,
        MomentPostPhase::Done
    );
    assert_eq!(posts(&server).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_posts_in_one_second_get_distinct_client_ids_and_are_both_sent() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let first = core.post_moment("one", None, text("one")).await.unwrap();
    let used = core.store.moment_post("one", &first.id).unwrap().client_id;
    // The second the first post took, found from its client ID.
    let content = super::post_content(&text("one"), &[]);
    let now = u32::try_from(chrono::Utc::now().timestamp()).unwrap();
    let taken = (now - 60..=now + 1)
        .find(|t| wechat_protocol::moments::post_client_id(*t, &content) == used)
        .unwrap();
    // Another post in that same second takes the next free one, its time and
    // client ID together.
    let (next, client_id) = core.free_client_id("one", taken, &text("one")).unwrap();
    assert_eq!(next, taken + 1);
    assert_eq!(
        client_id,
        wechat_protocol::moments::post_client_id(next, &content)
    );
    // Two posts admitted at once are both sent, under different client IDs.
    let second = core.post_moment("one", None, text("one")).await.unwrap();
    let finished = |id: &str| core.store.moment_post("one", id).unwrap().phase.finished();
    for _ in 0..400 {
        if finished(&first.id) && finished(&second.id) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_ne!(
        core.store.moment_post("one", &second.id).unwrap().client_id,
        used
    );
    let sent: Vec<String> = posts(&server).iter().map(|p| p.client_id.clone()).collect();
    assert_eq!(sent.len(), 2);
    assert_ne!(sent[0], sent[1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn posts_without_a_key_are_separate_jobs_each_sent_once() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let first = core.post_moment("one", None, text("one")).await.unwrap();
    let second = core.post_moment("one", None, text("one")).await.unwrap();
    assert_ne!(first.id, second.id);
    let finished = |id: &str| core.store.moment_post("one", id).unwrap().phase.finished();
    for _ in 0..400 {
        if finished(&first.id) && finished(&second.id) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for id in [&first.id, &second.id] {
        assert_eq!(
            core.store.moment_post("one", id).unwrap().phase,
            MomentPostPhase::Done
        );
    }
    assert_eq!(posts(&server).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_post_fails_and_a_lost_reply_needs_review() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    *server.post.lock().unwrap() = Answer::Refuse;
    let refused = post(&core, "refused", text("spam")).await;
    assert_eq!(refused.result.phase, MomentPostPhase::Failed);
    assert_eq!(refused.result.remote_outcome, MomentPostOutcome::Rejected);
    assert_eq!(refused.result.service_code, Some(201));
    assert_eq!(refused.result.code.as_deref(), Some("moments_rejected"));
    *server.post.lock().unwrap() = Answer::Lose;
    let lost = post(&core, "lost", text("lost")).await;
    assert_eq!(lost.result.phase, MomentPostPhase::NeedsReview);
    assert_eq!(lost.result.remote_outcome, MomentPostOutcome::Unknown);
    assert_eq!(lost.result.code.as_deref(), Some("moment_post_uncertain"));
    // Neither is sent again, and no feed read follows a post that did not
    // succeed.
    core.run_moment_post("one", &lost.operation.id)
        .await
        .unwrap();
    assert_eq!(posts(&server).len(), 2);
    assert!(!server
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|r| matches!(r, MomentsRequest::Timeline(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_interrupted_after_sending_needs_review_after_a_restart() {
    let server = Arc::new(Server::default());
    let (temporary, core) = fixture(server.clone());
    let (job, _) = core.admit_moment_post("one", "key", text("crash")).unwrap();
    // As if the daemon stopped right after handing the request over.
    let sealed = core.store.runtime("one", "account-state").unwrap().unwrap();
    let epoch = core.store.runtime("one", "logout-epoch").unwrap();
    assert!(core
        .store
        .begin_moment_post_step(
            "one",
            &job.operation.id,
            MomentPostPhase::Posting,
            &wechat_store::MomentPostFence {
                expected: &sealed,
                epoch: epoch.as_deref(),
                owner: &core.ownership_generation,
            },
        )
        .unwrap());
    let store = core.store.clone();
    drop(core);
    let restarted = Core::with_upstream(store, None, server.clone()).unwrap();
    let recovered = restarted
        .store
        .moment_post("one", &job.operation.id)
        .unwrap();
    assert_eq!(recovered.result.phase, MomentPostPhase::NeedsReview);
    restarted
        .run_moment_post("one", &job.operation.id)
        .await
        .unwrap();
    assert!(posts(&server).is_empty());
    drop(temporary);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_posts_are_refused_before_admission() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let mentioned = MomentPostRequest {
        mentions: vec!["wxid_friend".into()],
        ..text("hi")
    };
    let crowd = MomentPostRequest {
        visibility: None,
        mentions: (0..11).map(|n| format!("wxid_{n}")).collect(),
        ..text("hi")
    };
    let empty_list = MomentPostRequest {
        visibility: Some(MomentVisibility::VisibleTo {
            users: vec![],
            label_ids: vec![],
        }),
        ..text("hi")
    };
    for request in [text(""), text("bell\u{7}"), mentioned, crowd, empty_list] {
        let error = core
            .post_moment("one", Some("key"), request)
            .await
            .err()
            .unwrap();
        assert!(codes::INVALID_MOMENT_POST.is(&error), "{error:#}");
    }
    assert!(posts(&server).is_empty());
}

/// Store this account's post as the feed's newest row.
fn store_own_post(core: &Core, tid: u64, author: &str) {
    store_page(core, &MomentTimeline::Feed, &[(tid, author)]);
}

fn staged(tid: u64, author: &str) -> wechat_profile::StagedMoment {
    let object = object(tid, author, "mine");
    wechat_profile::stage_moment(&crate::moments_view::object_input(&object), true).unwrap()
}

/// Store a first page of the feed or an album.
fn store_page(core: &Core, timeline: &MomentTimeline, posts: &[(u64, &str)]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    let rows: Vec<_> = posts
        .iter()
        .map(|(tid, author)| staged(*tid, author))
        .collect();
    wechat_profile::apply_moments_page(&location, &keys, timeline, 0, &rows, &options).unwrap();
}

/// Store a post as a read by ID does, with no feed or album row.
fn store_unlisted(core: &Core, tid: u64, author: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    wechat_profile::apply_moment(&location, &keys, &staged(tid, author), &options).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_post_the_album_refresh_dropped_still_reads_as_deleted() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    core.moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .unwrap();
    // The newest own post, listed in the feed and in the own album, as an
    // album read leaves it.
    store_own_post(&core, BIG + 1, SELF);
    store_page(
        &core,
        &MomentTimeline::Album(SELF.into()),
        &[(BIG + 1, SELF)],
    );
    core.delete_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    // The album's first page, read again without the post, dropped its row,
    // as the official client's page window drops it.
    assert!(core
        .profile_reader_owned("one")
        .unwrap()
        .moment(BIG + 1)
        .unwrap()
        .is_none());
    // Within the receipt's 30 days it still reads as deleted, from what the
    // receipt keeps, without asking WeChat; its text and media are gone.
    let before = server.asked.lock().unwrap().len();
    for refresh in [false, true] {
        let read = core
            .moment("one", &(BIG + 1).to_string(), refresh)
            .await
            .unwrap();
        assert!(read.deleted);
        assert_eq!(read.id, (BIG + 1).to_string());
        assert_eq!(read.author, SELF);
        assert_eq!(read.created_at, 1_790_000_000);
        assert!(read.text.is_empty() && read.media.is_empty());
    }
    assert_eq!(server.asked.lock().unwrap().len(), before);
    let error = core
        .moment_media("one", &(BIG + 1).to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_NOT_FOUND.is(&error), "{error:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_an_own_post_removes_it_and_others_are_refused() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    // Creates sns.db as a read would.
    core.moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .unwrap();
    store_own_post(&core, BIG + 1, SELF);
    let deleted = core
        .delete_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    assert_eq!(deleted.profile_error, None);
    let asked = server.asked.lock().unwrap().clone();
    assert!(asked
        .iter()
        .any(|r| matches!(r, MomentsRequest::ObjectOp(id, ObjectOp::Delete) if *id == BIG + 1)));
    // Then the own album's first page is read again.
    assert!(asked
        .iter()
        .any(|r| matches!(r, MomentsRequest::UserPage(p) if p.username == SELF && p.max_id == 0)));
    // Its stored row stays, as the official client leaves it: the post
    // reads as deleted, with or without refresh, without asking WeChat
    // (which refuses a lookup of a deleted post). Its media are not served.
    let before = server.asked.lock().unwrap().len();
    for refresh in [false, true] {
        let read = core
            .moment("one", &(BIG + 1).to_string(), refresh)
            .await
            .unwrap();
        assert!(read.deleted);
        assert_eq!(read.text, "mine");
    }
    let error = core
        .moment_media("one", &(BIG + 1).to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_NOT_FOUND.is(&error), "{error:#}");
    // Deleting it again succeeds without a request.
    core.delete_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    assert_eq!(server.asked.lock().unwrap().len(), before);
    // The receipt is a runtime note of a listed kind.
    let key = format!("moment-deleted:{}", BIG + 1);
    assert!(core.store.runtime("one", &key).unwrap().is_some());
    // Someone else's post is refused without a request.
    store_own_post(&core, BIG + 2, "wxid_friend");
    let before = server.asked.lock().unwrap().len();
    let error = core
        .delete_moment("one", &(BIG + 2).to_string())
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_NOT_OWN.is(&error), "{error:#}");
    assert_eq!(server.asked.lock().unwrap().len(), before);
    // A lost reply leaves the outcome unknown; the post stays stored.
    store_own_post(&core, BIG + 3, SELF);
    *server.delete.lock().unwrap() = Answer::Lose;
    let error = core
        .delete_moment("one", &(BIG + 3).to_string())
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_DELETE_UNCERTAIN.is(&error), "{error:#}");
    assert!(core
        .moment("one", &(BIG + 3).to_string(), false)
        .await
        .is_ok());
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn photos(core: &Core, sizes: &[(u32, u32)]) -> MomentPostRequest {
    let sources = sizes
        .iter()
        .enumerate()
        .map(|(index, (w, h))| {
            core.upload_source("one", &format!("{index}.png"), "image/png", &png(*w, *h))
                .unwrap()
                .id
        })
        .collect();
    MomentPostRequest {
        content: MomentContent::Images {
            text: String::new(),
            sources,
        },
        visibility: Some(MomentVisibility::OnlyMe),
        mentions: vec![],
    }
}

fn uploads(server: &Server) -> Vec<wechat_protocol::moments::SnsUpload> {
    server.uploads.lock().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn photos_are_prepared_uploaded_once_each_posted_and_cached() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let request = photos(&core, &[(1600, 1200), (300, 200)]);
    let job = post(&core, "photos", request).await;
    assert_eq!(
        job.result.phase,
        MomentPostPhase::Done,
        "{:?}",
        job.result.code
    );
    assert_eq!((job.result.uploaded, job.result.media), (2, 2));
    let sent = uploads(&server);
    assert_eq!(sent.len(), 2);
    assert!(sent
        .iter()
        .all(|u| u.kind == wechat_protocol::moments::SnsUploadKind::Photo && u.cover.is_none()));
    // Scaled to fit 1440×1080 and written as JPEG.
    assert_eq!((sent[0].width, sent[0].height), (1440, 1080));
    assert_eq!(&sent[0].data[..2], b"\xff\xd8");
    assert!(sent[0].file_key.starts_with("publish_") && sent[0].file_key.ends_with("_0"));
    assert!(sent[1].file_key.ends_with("_1"));
    // The post names the uploads in order, with the prepared sizes.
    let request = posts(&server).remove(0);
    let PostContent::Photos(media) = &request.object.content else {
        panic!("a photo post expected");
    };
    assert_eq!(media[1].url, "http://mmsns.example.qpic.cn/mmsns/item2/0");
    assert_eq!(media[0].total_size, sent[0].data.len() as u64);
    assert_eq!((media[1].width, media[1].height), (300, 200));
    // The uploaded photos are in the Moments cache: read without a download.
    let cached = core
        .moment_media("one", &NEW_POST.to_string(), 0, false)
        .await
        .unwrap();
    assert_eq!(cached.bytes, sent[0].data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_own_unlisted_post_reads_and_serves_cached_media_when_wechat_cannot_answer() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let request = photos(&core, &[(64, 64)]);
    let job = post(&core, "offline", request).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    let sent = uploads(&server);
    // The post loses its feed row, as a deletion elsewhere would leave it:
    // stored and cached, listed nowhere, no deletion receipt here.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    wechat_profile::apply_moment_deleted(&location, &keys, NEW_POST, &options).unwrap();
    // WeChat can't be asked: every single-post read fails.
    *server.detail.lock().unwrap() = Detail::Refuse(-1);
    let id = NEW_POST.to_string();
    let asked = || server.asked.lock().unwrap().len();
    // Cached media are served without asking WeChat.
    let before = asked();
    let cached = core.moment_media("one", &id, 0, false).await.unwrap();
    assert_eq!(cached.bytes, sent[0].data);
    assert_eq!(asked(), before);
    // The read asks once, and the failed check leaves the post as stored.
    let read = core.moment("one", &id, false).await.unwrap();
    assert!(!read.deleted);
    assert_eq!(asked(), before + 1);
    // So does a reply without the post.
    *server.detail.lock().unwrap() = Detail::Missing;
    assert!(!core.moment("one", &id, false).await.unwrap().deleted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_routes_are_kept_for_the_session() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let reads = || {
        server
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r, MomentsRequest::CdnRoutes))
            .count()
    };
    core.download_routes("one", false).await.unwrap();
    core.download_routes("one", false).await.unwrap();
    assert_eq!(reads(), 1, "kept within the session");
    // A stale route asks for them fresh.
    core.download_routes("one", true).await.unwrap();
    assert_eq!(reads(), 2);
    // Another session (here a sign-out's epoch) reads them again.
    core.store.put_runtime("one", "logout-epoch", b"2").unwrap();
    core.download_routes("one", false).await.unwrap();
    assert_eq!(reads(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_upload_an_unfinished_post_needs_is_not_deleted() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let request = photos(&core, &[(64, 64)]);
    let source = request.content.sources()[0].clone();
    // Admitted and not yet run: its upload stays.
    core.admit_moment_post("one", "kept", request).unwrap();
    let error = core.release_upload("one", &source).err().unwrap();
    assert!(codes::UPLOAD_IN_USE.is(&error), "{error:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_review_releases_its_upload() {
    let server = Arc::new(Server::default());
    let (temporary, core) = fixture(server.clone());
    *server.post.lock().unwrap() = Answer::Lose;
    let request = photos(&core, &[(64, 64)]);
    let source = request.content.sources()[0].clone();
    let lost = post(&core, "lost", request).await;
    assert_eq!(lost.result.phase, MomentPostPhase::NeedsReview);
    // Waiting for review: its upload stays.
    let error = core.release_upload("one", &source).err().unwrap();
    assert!(codes::UPLOAD_IN_USE.is(&error), "{error:#}");
    // Past the review window, retention expires the review; the upload is
    // then released as `DELETE /uploads/{id}` does.
    let old = chrono::Utc::now() - chrono::Duration::days(wechat_store::REVIEW_DAYS + 1);
    rusqlite::Connection::open(
        temporary
            .path()
            .join("data/accounts/one/agent/control.sqlite"),
    )
    .unwrap()
    .execute(
        "UPDATE operations SET updated_at=?1 WHERE id=?2",
        [old.to_rfc3339(), lost.operation.id.clone()],
    )
    .unwrap();
    let step = core
        .store
        .retention_step("one", wechat_store::unix_seconds(), 0)
        .unwrap();
    assert_eq!(step.expired_reviews, 1);
    assert!(core.release_upload("one", &source).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_upload_fails_and_a_lost_one_needs_review_without_posting() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    *server.upload.lock().unwrap() = Answer::Refuse;
    let request = photos(&core, &[(64, 64), (64, 64)]);
    let refused = post(&core, "refused", request).await;
    assert_eq!(refused.result.phase, MomentPostPhase::Failed);
    assert_eq!(refused.result.remote_outcome, MomentPostOutcome::Rejected);
    assert_eq!(
        refused.result.code.as_deref(),
        Some("moment_upload_rejected")
    );
    assert_eq!(uploads(&server).len(), 1);
    *server.upload.lock().unwrap() = Answer::Lose;
    let request = photos(&core, &[(64, 64)]);
    let lost = post(&core, "lost", request).await;
    assert_eq!(lost.result.phase, MomentPostPhase::NeedsReview);
    assert_eq!(lost.result.code.as_deref(), Some("moment_upload_uncertain"));
    // Nothing was posted, and nothing is uploaded again.
    core.run_moment_post("one", &lost.operation.id)
        .await
        .unwrap();
    assert_eq!(uploads(&server).len(), 2);
    assert!(posts(&server).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cdn_4xx_is_a_refusal_and_a_5xx_needs_review() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    // The CDN refuses the request without storing anything: nothing can have
    // been posted, so the job fails.
    *server.upload_status.lock().unwrap() = Some(400);
    let refused = post(&core, "bad-request", photos(&core, &[(64, 64)])).await;
    assert_eq!(
        (refused.result.phase, refused.result.remote_outcome),
        (MomentPostPhase::Failed, MomentPostOutcome::Rejected)
    );
    assert_eq!(
        refused.result.code.as_deref(),
        Some("moment_upload_rejected")
    );
    // A server error may come after the CDN stored the file.
    *server.upload_status.lock().unwrap() = Some(503);
    let unknown = post(&core, "server-error", photos(&core, &[(64, 64)])).await;
    assert_eq!(unknown.result.phase, MomentPostPhase::NeedsReview);
    assert_eq!(
        unknown.result.code.as_deref(),
        Some("moment_upload_uncertain")
    );
    assert_eq!(uploads(&server).len(), 2);
    assert!(posts(&server).is_empty());
    // The host can't open the connection the upload needs: nothing was sent.
    *server.upload_status.lock().unwrap() = None;
    *server.upload_unsupported.lock().unwrap() = true;
    let unsupported = post(&core, "no-tls", photos(&core, &[(64, 64)])).await;
    assert_eq!(
        (unsupported.result.phase, unsupported.result.remote_outcome),
        (MomentPostPhase::Failed, MomentPostOutcome::NotAttempted)
    );
    assert_eq!(
        unsupported.result.code.as_deref(),
        Some("moment_upload_unsupported")
    );
    assert!(posts(&server).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_photos_fail_before_any_upload() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let source = core
        .upload_source("one", "notes.txt", "text/plain", b"not a photo")
        .unwrap();
    let request = MomentPostRequest {
        content: MomentContent::Images {
            text: "x".into(),
            sources: vec![source.id],
        },
        visibility: None,
        mentions: vec![],
    };
    let job = post(&core, "bad", request).await;
    assert_eq!(job.result.phase, MomentPostPhase::Failed);
    assert_eq!(job.result.remote_outcome, MomentPostOutcome::NotAttempted);
    assert_eq!(
        job.result.code.as_deref(),
        Some("moment_post_media_unsupported")
    );
    assert!(uploads(&server).is_empty());
    // Ten photos are refused at admission.
    let ten = MomentPostRequest {
        content: MomentContent::Images {
            text: String::new(),
            sources: vec!["s".into(); 10],
        },
        visibility: None,
        mentions: vec![],
    };
    let error = core
        .post_moment("one", Some("ten"), ten)
        .await
        .err()
        .unwrap();
    assert!(codes::INVALID_MOMENT_POST.is(&error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_is_transcoded_uploaded_with_its_cover_and_cached() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let dir = wechat_platform::private_tempdir("wechat-moments-post-video-").unwrap();
    let path = dir.path().join("clip.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg("testsrc=size=640x360:rate=30:duration=2")
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let source = core
        .upload_source(
            "one",
            "clip.mp4",
            "video/mp4",
            &std::fs::read(&path).unwrap(),
        )
        .unwrap();
    let request = MomentPostRequest {
        content: MomentContent::Video {
            text: "clip".into(),
            source: source.id,
        },
        visibility: Some(MomentVisibility::OnlyMe),
        mentions: vec![],
    };
    let job = post(&core, "video", request).await;
    assert_eq!(
        job.result.phase,
        MomentPostPhase::Done,
        "{:?}",
        job.result.code
    );
    let sent = uploads(&server);
    let [upload] = sent.as_slice() else {
        panic!("one upload expected");
    };
    assert_eq!(upload.kind, wechat_protocol::moments::SnsUploadKind::Video);
    assert_eq!((upload.width, upload.height), (640, 352));
    assert_eq!(&upload.data[4..8], b"ftyp");
    let cover = upload.cover.clone().unwrap();
    let request = posts(&server).remove(0);
    let PostContent::Video(media) = &request.object.content else {
        panic!("a video post expected");
    };
    assert_eq!(
        media.md5,
        crate::media::hex_string(&wechat_protocol::crypto::md5(&upload.data))
    );
    assert_eq!(request.object.text, "clip");
    let id = NEW_POST.to_string();
    let video = core.moment_media("one", &id, 0, false).await.unwrap();
    assert_eq!(video.bytes, upload.data);
    let thumb = core.moment_media("one", &id, 0, true).await.unwrap();
    assert_eq!(thumb.bytes, cover);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_job_cannot_be_cancelled() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let (job, _) = core.admit_moment_post("one", "key", text("hi")).unwrap();
    let error = core
        .cancel_operation("one", &job.operation.id)
        .err()
        .unwrap();
    assert!(codes::OPERATION_CANNOT_CANCEL.is(&error), "{error:#}");
    let still = core.store.moment_post("one", &job.operation.id).unwrap();
    assert_eq!(
        still.job().unwrap().state,
        wechat_store::MomentPostState::Queued
    );
    // It still runs to its end.
    core.run_moment_post("one", &job.operation.id)
        .await
        .unwrap();
    let done = core.store.moment_post("one", &job.operation.id).unwrap();
    assert_eq!(done.result.phase, MomentPostPhase::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_after_acceptance_stop_when_the_account_signed_out_meanwhile() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    // Creates sns.db as a read would.
    core.moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .unwrap();
    *server.sign_out_on_accept.lock().unwrap() = Some(core.store.clone());
    let job = post(&core, "post", photos(&core, &[(64, 64)])).await;
    // WeChat accepted the post; nothing is written for the old session.
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    assert_eq!(job.result.remote_outcome, MomentPostOutcome::Accepted);
    assert!(job.result.profile_error.is_some());
    // No cache copy was written for the old session.
    let (location, _) = core.profile_location_keys("one").unwrap();
    let mut pending = vec![location.root().join("cache")];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            assert!(
                path.is_dir() || !path.to_string_lossy().contains("/Sns/"),
                "{}",
                path.display()
            );
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    // A deletion WeChat accepts is reported as done even when the session
    // changed before its credentials were saved; its local writes are
    // refused for the old session.
    core.store.clear_runtime("one", "logout-epoch").unwrap();
    store_own_post(&core, BIG + 1, SELF);
    *server.sign_out_on_accept.lock().unwrap() = Some(core.store.clone());
    let deleted = core
        .delete_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    assert!(deleted.profile_error.is_some());
    let key = format!("moment-deleted:{}", BIG + 1);
    assert!(core.store.runtime("one", &key).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn photos_post_without_an_image_key_and_skip_their_cache_copies() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let path = core.store.keys_file("one").unwrap().unwrap();
    let mut keys = wechat_profile::KeyFile::load(&path).unwrap();
    keys.image_dat = None;
    let without = path.with_file_name("profile-keys-without-image-key.json");
    keys.write_new(&without).unwrap();
    core.store.set_keys_file("one", &without).unwrap();
    let job = post(&core, "photos", photos(&core, &[(64, 64), (32, 32)])).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    assert_eq!(job.result.profile_error, None);
}

fn details(server: &Server) -> usize {
    server
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|r| matches!(r, MomentsRequest::ObjectDetail(_)))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_the_receipt_expires_an_unlisted_own_post_is_checked_once_per_read() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    core.moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .unwrap();
    store_own_post(&core, BIG + 1, SELF);
    core.delete_moment("one", &(BIG + 1).to_string())
        .await
        .unwrap();
    // As retention does after 30 days. The post stays stored but is listed
    // nowhere.
    core.store
        .clear_runtime("one", &format!("moment-deleted:{}", BIG + 1))
        .unwrap();
    let id = (BIG + 1).to_string();
    let read = |refresh| core.moment("one", &id, refresh);
    // A refusal whose code does not say "deleted" leaves the post as stored
    // on a plain read, so it reads offline too; a refresh keeps the error.
    *server.detail.lock().unwrap() = Detail::Refuse(201);
    assert!(!read(false).await.unwrap().deleted);
    let error = read(true).await.err().unwrap();
    assert!(codes::MOMENTS_REJECTED.is(&error), "{error:#}");
    assert_eq!(details(&server), 2);
    // WeChat refuses a read of a deleted own post with -2 (observed live):
    // the stored post reads as deleted, with or without refresh.
    *server.detail.lock().unwrap() = Detail::Refuse(-2);
    for refresh in [false, true] {
        let deleted = read(refresh).await.unwrap();
        assert!(deleted.deleted);
        assert_eq!(deleted.text, "mine");
    }
    assert_eq!(details(&server), 4);
    // WeChat returns the post with its own deletion flag: deleted.
    *server.detail.lock().unwrap() = Detail::Return(1);
    assert!(read(false).await.unwrap().deleted);
    assert_eq!(details(&server), 5);
    // WeChat returns the post: it is not deleted, and is stored again.
    *server.detail.lock().unwrap() = Detail::Return(0);
    let live = read(false).await.unwrap();
    assert!(!live.deleted);
    assert_eq!(details(&server), 6);
    // Not being listed alone marks nothing: each plain read asks again.
    assert!(!read(false).await.unwrap().deleted);
    assert_eq!(details(&server), 7);
    // A listed own post, and someone else's unlisted one, are read from the
    // profile without asking.
    store_own_post(&core, BIG + 2, SELF);
    store_unlisted(&core, BIG + 3, "wxid_friend");
    for id in [BIG + 2, BIG + 3] {
        assert!(
            !core
                .moment("one", &id.to_string(), false)
                .await
                .unwrap()
                .deleted
        );
    }
    assert_eq!(details(&server), 7);
    // Anywhere else -2 is only a refusal: a refreshed listed own post, a
    // friend's post, a post not stored.
    *server.detail.lock().unwrap() = Detail::Refuse(-2);
    for id in [BIG + 2, BIG + 3, BIG + 9] {
        let error = core
            .moment("one", &id.to_string(), true)
            .await
            .err()
            .unwrap();
        assert!(codes::MOMENTS_REJECTED.is(&error), "{error:#}");
    }
    assert_eq!(details(&server), 10);
    // Deleting the post WeChat reports deleted still sends CGI 218: only
    // WeChat's acceptance is recorded. A refusal (as for a post already
    // deleted from the phone) is returned, and nothing is recorded.
    let deletions = || {
        server
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r, MomentsRequest::ObjectOp(_, ObjectOp::Delete)))
            .count()
    };
    let key = format!("moment-deleted:{}", BIG + 1);
    *server.delete.lock().unwrap() = Answer::Refuse;
    let before = deletions();
    let error = core.delete_moment("one", &id).await.err().unwrap();
    assert!(codes::MOMENTS_REJECTED.is(&error), "{error:#}");
    assert_eq!(deletions(), before + 1);
    assert!(core.store.runtime("one", &key).unwrap().is_none());
    // Accepted, it is recorded; deleting it again then sends nothing.
    *server.delete.lock().unwrap() = Answer::Accept;
    core.delete_moment("one", &id).await.unwrap();
    assert_eq!(deletions(), before + 2);
    assert!(core.store.runtime("one", &key).unwrap().is_some());
    core.delete_moment("one", &id).await.unwrap();
    assert_eq!(deletions(), before + 2);
    assert!(read(false).await.unwrap().deleted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lists_leave_out_a_deleted_post_the_album_still_holds() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    core.moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .unwrap();
    let album = MomentTimeline::Album(SELF.into());
    store_page(&core, &album, &[(BIG + 5, SELF), (BIG + 4, SELF)]);
    // The album read after the deletion fails, so its row stays.
    *server.album.lock().unwrap() = Answer::Refuse;
    core.delete_moment("one", &(BIG + 4).to_string())
        .await
        .unwrap();
    let below = (BIG + 5).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(Some(SELF), Some(&below), None).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        page.items.is_empty(),
        "{:?}",
        page.items.iter().map(|m| &m.id).collect::<Vec<_>>()
    );
    // Read by ID, it is there, marked deleted.
    assert!(
        core.moment("one", &(BIG + 4).to_string(), false)
            .await
            .unwrap()
            .deleted
    );
}

fn published_events(core: &Core) -> Vec<crate::MomentPublishedEvent> {
    core.store
        .events("one", 0, 200)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == wechat_store::EventKind::MomentPublished.as_str())
        .map(|e| serde_json::from_value(e.data).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_publish_emits_moment_published_once_and_dedups_sync_echo() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    let job = post(&core, "pub-1", text("hello")).await;
    assert_eq!(job.result.phase, MomentPostPhase::Done);
    let expected = crate::MomentPublishedEvent {
        moment_id: NEW_POST.to_string(),
        author: SELF.into(),
        author_name: None,
        created_at: 1_790_000_000,
        origin: crate::MomentPublishedOrigin::Local,
        operation_id: Some(job.operation.id.clone()),
    };
    assert_eq!(published_events(&core), vec![expected.clone()]);
    // Feed status and moment_feed.updated stay strictly friend-only.
    assert_eq!(core.moments_status("one").await.unwrap().feed, None);
    assert!(!core
        .store
        .events("one", 0, 200)
        .unwrap()
        .iter()
        .any(|e| e.kind == wechat_store::EventKind::MomentFeedUpdated.as_str()));

    // A later CmdId 45 echo of the same post ID must not emit a second event.
    let echo = server.posted.lock().unwrap().clone().unwrap();
    let payload = wechat_protocol::protobuf::message(&[
        wechat_protocol::protobuf::uint(1, echo.id),
        wechat_protocol::protobuf::bytes(2, echo.username.as_bytes()),
        wechat_protocol::protobuf::bytes(3, b"Me"),
        wechat_protocol::protobuf::uint(4, u64::from(echo.create_time)),
        wechat_protocol::protobuf::bytes(5, &wechat_protocol::protobuf::buffer(&echo.object_desc)),
    ])
    .unwrap();
    let reply = wechat_protocol::moments::SyncReply {
        commands: vec![wechat_protocol::moments::SyncItem {
            id: wechat_protocol::moments::SYNC_CMD_OBJECT,
            payload,
        }],
        ..Default::default()
    };
    core.stage_moments_reply("one", &reply).unwrap();
    core.apply_staged_moments("one").await.unwrap();
    assert_eq!(published_events(&core), vec![expected]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_or_uncertain_posts_emit_nothing_and_profile_error_does_not_reemit() {
    let server = Arc::new(Server::default());
    let (_temporary, core) = fixture(server.clone());
    *server.post.lock().unwrap() = Answer::Refuse;
    let refused = post(&core, "refused", text("nope")).await;
    assert_eq!(refused.result.phase, MomentPostPhase::Failed);
    *server.post.lock().unwrap() = Answer::Lose;
    let lost = post(&core, "lost", text("maybe")).await;
    assert_eq!(lost.result.phase, MomentPostPhase::NeedsReview);
    assert!(published_events(&core).is_empty());

    // Accepted post whose follow-up profile write fails records profile_error
    // via Done -> Done without emitting a second moment.published event.
    *server.post.lock().unwrap() = Answer::Accept;
    *server.sign_out_on_accept.lock().unwrap() = Some(core.store.clone());
    let done = post(&core, "ok-with-profile-err", text("sent")).await;
    assert_eq!(done.result.phase, MomentPostPhase::Done);
    assert!(done.result.profile_error.is_some());
    assert_eq!(published_events(&core).len(), 1);
}

#[test]
fn local_published_event_resolves_author_name_and_time_fallbacks() {
    use crate::moments_feed_status::local_published_event;
    // XML username wins over object.username and plan.own; nickname and create_time kept.
    let mut xml_obj = object(NEW_POST, "wxid_xml", "hi");
    xml_obj.username = "wxid_proto".into();
    xml_obj.nickname = "Display".into();
    let ev = local_published_event("op-1", "wxid_plan_own", 1_700_000_123, &xml_obj);
    assert_eq!(ev.author, "wxid_xml");
    assert_eq!(ev.author_name.as_deref(), Some("Display"));
    assert_eq!(ev.created_at, 1_790_000_000);
    assert_eq!(ev.origin, crate::MomentPublishedOrigin::Local);
    assert_eq!(ev.operation_id.as_deref(), Some("op-1"));

    // Unparseable XML falls back to object.username; zero create_time falls back to plan.
    let proto_obj = SnsObject {
        id: NEW_POST,
        username: "wxid_proto".into(),
        nickname: String::new(),
        create_time: 0,
        object_desc: b"not-xml".to_vec(),
        ..Default::default()
    };
    let ev = local_published_event("op-2", "wxid_plan_own", 1_700_000_123, &proto_obj);
    assert_eq!(ev.author, "wxid_proto");
    assert_eq!(ev.author_name, None);
    assert_eq!(ev.created_at, 1_700_000_123);

    // Empty XML username and empty object.username fall back to plan.own.
    let empty_obj = SnsObject {
        id: NEW_POST,
        username: String::new(),
        create_time: 0,
        object_desc: b"<TimelineObject><username></username></TimelineObject>".to_vec(),
        ..Default::default()
    };
    let ev = local_published_event("op-3", "wxid_plan_own", 1_700_000_123, &empty_obj);
    assert_eq!(ev.author, "wxid_plan_own");
}

#[path = "moments_post_cards_tests.rs"]
mod cards;
