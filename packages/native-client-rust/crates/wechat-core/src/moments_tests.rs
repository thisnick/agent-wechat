use super::*;
use wechat_profile::MomentObject;
use wechat_store::Store;

const BIG: u64 = 1 << 63;

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    (temporary, core)
}

/// An accepted login, as the media storage tests set one up.
fn login_state() -> AccountState {
    let mut state = crate::runtime::tests::state();
    state.device.device_id = vec![b'A'; 16];
    state.uin = 7;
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

/// Store a first feed page of `tids` (newest first after sorting).
fn store_page(core: &Core, tids: &[u64]) {
    store_list(core, &MomentTimeline::Feed, tids);
}

/// Store a first page of `tids` in the feed or an album.
fn store_list(core: &Core, timeline: &MomentTimeline, tids: &[u64]) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    let rows: Vec<_> = tids
        .iter()
        .map(|tid| {
            let xml = format!(
                "<TimelineObject><username>wxid_friend</username><contentDesc>post {tid}</contentDesc>\
                 <ContentObject><type>2</type></ContentObject></TimelineObject>"
            );
            wechat_profile::stage_moment(
                &MomentObject {
                    id: *tid,
                    nickname: "Friend".into(),
                    create_time: 1_790_000_000,
                    object_desc: xml.into_bytes(),
                    ..Default::default()
                },
                true,
            )
            .unwrap()
        })
        .collect();
    wechat_profile::apply_moments_page(&location, &keys, timeline, 0, &rows, &options).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remembered_end_settles_the_last_page_until_it_is_forgotten() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    let album = MomentTimeline::Album("wxid_friend".into());
    store_list(&core, &album, &[t(3), t(2), t(1)]);
    // As if an album reply below t1 had returned nothing.
    core.remember_moments("one", |m| {
        m.ends.insert(
            "wxid_friend".into(),
            ListEnd {
                below: t(1),
                notice: None,
            },
        );
    });
    let query = |before: u64| {
        let before = before.to_string();
        MomentQuery::new(Some("wxid_friend"), Some(&before), Some(10)).unwrap()
    };
    let page = core.moments_page("one", query(t(3))).await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next, None);
    let page = core.moments_page("one", query(t(1))).await.unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
    // Signing out (or binding the profile again) forgets it.
    core.clear_ephemeral_account_caches("one");
    assert!(core.moments_memory("one").ends.is_empty());
    let page = core.moments_page("one", query(t(3))).await.unwrap();
    assert_eq!(page.next, Some(t(1).to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_album_that_ended_stops_at_its_end_with_the_server_notice() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    let album = MomentTimeline::Album("wxid_friend".into());
    store_list(&core, &album, &[t(4), t(3), t(2), t(1)]);
    // As if a limited album reply (code 2003) had ended at t3 with a footer.
    core.remember_moments("one", |m| {
        m.ends.insert(
            "wxid_friend".into(),
            ListEnd {
                below: t(3),
                notice: Some("Only the last 3 days are shown".into()),
            },
        );
    });
    let before = t(4).to_string();
    let query = MomentQuery::new(Some("wxid_friend"), Some(&before), Some(10)).unwrap();
    let page = core.moments_page("one", query).await.unwrap();
    // t3's stored flag is 0, but the album ended there: older rows are not served.
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, t(3).to_string());
    assert_eq!(page.next, None);
    assert_eq!(
        page.notice.as_deref(),
        Some("Only the last 3 days are shown")
    );
    let before = t(3).to_string();
    let query = MomentQuery::new(Some("wxid_friend"), Some(&before), Some(10)).unwrap();
    let page = core.moments_page("one", query).await.unwrap();
    assert!(page.items.is_empty() && page.next.is_none());
    assert_eq!(
        page.notice.as_deref(),
        Some("Only the last 3 days are shown")
    );
    // The feed is a separate list: its pages carry no album notice.
    store_page(&core, &[t(9), t(8), t(7)]);
    let before = t(9).to_string();
    let feed = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(feed.items.len(), 2);
    assert!(feed.notice.is_none());
}

fn server_post(id: u64, xml: &str) -> SnsObject {
    SnsObject {
        id,
        username: "wxid_friend".into(),
        create_time: 1_790_000_000,
        object_desc: xml.as_bytes().to_vec(),
        ..Default::default()
    }
}

fn fetched(objects: Vec<SnsObject>, skipped: Vec<SkippedObject>) -> FetchedPage {
    FetchedPage {
        objects: Some(objects),
        first_page_md5: None,
        session: None,
        album: None,
        skipped,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn posts_that_cannot_be_read_never_empty_a_page() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(5), t(4), t(3)]);
    let feed = MomentTimeline::Feed;
    let good = "<TimelineObject><username>wxid_friend</username><contentDesc>new</contentDesc></TimelineObject>";
    let unreadable = SkippedObject {
        index: 0,
        id: Some(t(4)),
        error: "Invalid Moments field 3".into(),
    };
    // Every post undecodable, or every post unstorable: a coded error, nothing written.
    let error = core
        .store_moments(
            "one",
            "wxid_self",
            &feed,
            0,
            false,
            fetched(vec![], vec![unreadable.clone()]),
        )
        .err()
        .unwrap();
    assert!(codes::MOMENTS_REPLY_INVALID.is(&error));
    let error = core
        .store_moments(
            "one",
            "wxid_self",
            &feed,
            0,
            false,
            fetched(vec![server_post(t(4), "<broken")], vec![]),
        )
        .err()
        .unwrap();
    assert!(codes::MOMENTS_REPLY_INVALID.is(&error));
    let rows = |core: &Core| {
        core.profile_reader("one")
            .unwrap()
            .moments(&feed, None, 10)
            .unwrap()
            .into_iter()
            .map(|r| (r.tid, r.post.map(|p| p.content_desc)))
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(&core).len(), 3);
    // A page with readable posts is written; the undecodable post keeps its
    // stored row instead of being dropped as deleted on the server.
    let page = fetched(
        vec![server_post(t(5), good), server_post(t(3), good)],
        vec![unreadable],
    );
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    let stored = rows(&core);
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[0].1.as_deref(), Some("new"));
    assert_eq!(stored[1], (t(4), Some(format!("post {}", t(4)))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_posts_and_posts_without_an_id_keep_stored_rows() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(5), t(4), t(3)]);
    let feed = MomentTimeline::Feed;
    let unchanged = |id: u64| SnsObject {
        no_change: 1,
        ..server_post(id, "")
    };
    let rows = |core: &Core| {
        core.profile_reader("one")
            .unwrap()
            .moments(&feed, None, 10)
            .unwrap()
            .into_iter()
            .map(|r| (r.tid, r.post.map(|p| p.content_desc)))
            .collect::<Vec<_>>()
    };
    // A page whose posts are all unchanged is no failure.
    let page = fetched(
        vec![unchanged(t(5)), unchanged(t(4)), unchanged(t(3))],
        vec![],
    );
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    assert_eq!(rows(&core).len(), 3);
    assert_eq!(rows(&core)[1], (t(4), Some(format!("post {}", t(4)))));
    // One unchanged and one unstorable post: stored, the unstorable one kept.
    let page = fetched(vec![unchanged(t(5)), server_post(t(4), "<broken")], vec![]);
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    assert_eq!(rows(&core).len(), 3);
    // A post that could not be read and has no ID: nothing in the window is
    // removed, though t4 is not on the page.
    let good = "<TimelineObject><username>wxid_friend</username><contentDesc>new</contentDesc></TimelineObject>";
    let nameless = SkippedObject {
        index: 1,
        id: None,
        error: "SnsObject field 2: length-delimited value runs past the end".into(),
    };
    let page = fetched(
        vec![server_post(t(5), good), server_post(t(3), good)],
        vec![nameless],
    );
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    let stored = rows(&core);
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[1], (t(4), Some(format!("post {}", t(4)))));
    assert_eq!(stored[0].1.as_deref(), Some("new"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_feed_session_is_kept_once_its_reply_is_stored_and_the_feed_has_no_end() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(3), t(2), t(1)]);
    let feed = MomentTimeline::Feed;
    let with_session = |objects: Vec<SnsObject>, session: &[u8]| FetchedPage {
        session: Some(session.to_vec()),
        ..fetched(objects, vec![])
    };
    // An empty page below t1: stored, its session kept, and no end remembered,
    // so the next request below t1 asks the server again.
    let refreshed = core
        .store_moments(
            "one",
            "wxid_self",
            &feed,
            t(1),
            false,
            with_session(vec![], b"s1"),
        )
        .unwrap();
    assert!(!refreshed.found);
    let memory = core.moments_memory("one");
    assert_eq!(memory.session, b"s1");
    assert!(memory.ends.is_empty());
    assert_eq!(
        core.profile_reader("one")
            .unwrap()
            .moment_break_flag(&feed, t(1))
            .unwrap(),
        Some(1)
    );
    // A reply that is not stored leaves the session as it was.
    let broken = with_session(vec![server_post(t(9), "<broken")], b"s2");
    assert!(core
        .store_moments("one", "wxid_self", &feed, 0, false, broken)
        .is_err());
    assert_eq!(core.moments_memory("one").session, b"s1");
    // An unchanged first page keeps its session.
    let unchanged = FetchedPage {
        objects: None,
        ..with_session(vec![], b"s3")
    };
    core.store_moments("one", "wxid_self", &feed, 0, false, unchanged)
        .unwrap();
    assert_eq!(core.moments_memory("one").session, b"s3");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_page_hash_is_kept_only_when_every_post_was_stored() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    let feed = MomentTimeline::Feed;
    let good = "<TimelineObject><username>wxid_friend</username><contentDesc>new</contentDesc></TimelineObject>";
    let first = |objects: Vec<SnsObject>, skipped: Vec<SkippedObject>, md5: &str| FetchedPage {
        first_page_md5: Some(md5.into()),
        ..fetched(objects, skipped)
    };
    // The newest post failed to store: its row is kept without content, so
    // an "unchanged" reply must not settle this page.
    let page = first(
        vec![server_post(t(9), "<broken"), server_post(t(8), good)],
        vec![],
        "h1",
    );
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    assert_eq!(core.moments_memory("one").feed_md5, "");
    // A post skipped with its ID: the same.
    let skipped = SkippedObject {
        index: 0,
        id: Some(t(9)),
        error: "SnsObject field 3: wrong length".into(),
    };
    let page = first(vec![server_post(t(8), good)], vec![skipped], "h2");
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    assert_eq!(core.moments_memory("one").feed_md5, "");
    // Every post stored: the hash is kept.
    let page = first(
        vec![server_post(t(9), good), server_post(t(8), good)],
        vec![],
        "h3",
    );
    core.store_moments("one", "wxid_self", &feed, 0, false, page)
        .unwrap();
    assert_eq!(core.moments_memory("one").feed_md5, "h3");
}

/// A native upstream for Moments tests. It records the reads asked for and
/// answers feed and album reads with the pages set here; any other read is
/// rejected at the envelope with -13. Media downloads return one PNG.
#[derive(Default)]
struct MomentsServer {
    http: Arc<PngServer>,
    feed: std::sync::Mutex<Option<wechat_protocol::moments::TimelinePage>>,
    album: std::sync::Mutex<Option<wechat_protocol::moments::UserPage>>,
    detail: std::sync::Mutex<Option<SnsObject>>,
    asked: std::sync::Mutex<Vec<crate::moments_upstream::MomentsRequest>>,
    channels_video: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    channels_error: std::sync::Mutex<Option<String>>,
    channels_asked: std::sync::Mutex<Vec<(u64, String)>>,
}

#[derive(Default)]
struct PngServer {
    requests: std::sync::atomic::AtomicUsize,
    urls: std::sync::Mutex<Vec<String>>,
    body_override: std::sync::Mutex<Option<Vec<u8>>>,
}

const PNG: &str =
    "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478\
                   9c63606060f80f00010401005fe5c34b0000000049454e44ae426082";

fn png() -> Vec<u8> {
    let hex: String = PNG.split_whitespace().collect();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

impl wechat_protocol::transport::HttpTransport for PngServer {
    fn send<'a>(
        &'a self,
        request: wechat_protocol::transport::HttpRequest,
    ) -> wechat_protocol::transport::TransportFuture<
        'a,
        Result<wechat_protocol::transport::HttpResponse>,
    > {
        self.requests
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.urls.lock().unwrap().push(request.url.to_string());
        let body = self
            .body_override
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(png);
        Box::pin(async move {
            Ok(wechat_protocol::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body,
            })
        })
    }
}

struct MomentsTestHttp {
    png: Arc<PngServer>,
    channels_video: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
}

impl wechat_protocol::transport::HttpTransport for MomentsTestHttp {
    fn send<'a>(
        &'a self,
        request: wechat_protocol::transport::HttpRequest,
    ) -> wechat_protocol::transport::TransportFuture<
        'a,
        Result<wechat_protocol::transport::HttpResponse>,
    > {
        if matches!(
            request.url.host_str(),
            Some("finder.video.qq.com" | "wxapp.tc.qq.com")
        ) {
            let mut body = self
                .channels_video
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default();
            let ks = wechat_media::channels::channels_prefix_keystream(0);
            wechat_media::channels::apply_channels_prefix(&mut body, 0, &ks);
            return Box::pin(async move {
                Ok(wechat_protocol::transport::HttpResponse {
                    status: 200,
                    headers: vec![
                        ("content-type".into(), "video/mp4".into()),
                        ("content-length".into(), body.len().to_string()),
                    ],
                    body,
                })
            });
        }
        self.png.send(request)
    }

    fn send_streaming_async<'a>(
        &'a self,
        request: wechat_protocol::transport::HttpRequest,
        sink: &'a mut dyn wechat_protocol::transport::AsyncHttpBodySink,
    ) -> wechat_protocol::transport::TransportFuture<
        'a,
        Result<wechat_protocol::transport::HttpResponseHead>,
    > {
        if matches!(
            request.url.host_str(),
            Some("finder.video.qq.com" | "wxapp.tc.qq.com")
        ) {
            let mut body = self
                .channels_video
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default();
            let ks = wechat_media::channels::channels_prefix_keystream(0);
            wechat_media::channels::apply_channels_prefix(&mut body, 0, &ks);
            return Box::pin(async move {
                let head = wechat_protocol::transport::HttpResponseHead {
                    status: 200,
                    headers: vec![
                        ("content-type".into(), "video/mp4".into()),
                        ("content-length".into(), body.len().to_string()),
                    ],
                };
                sink.head(&head).await?;
                if !body.is_empty() {
                    sink.chunk(&body).await?;
                }
                Ok(head)
            });
        }
        self.png.send_streaming_async(request, sink)
    }
}

impl crate::upstream::Upstream for MomentsServer {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }
    fn moments(
        &self,
        _: &mut AccountState,
        request: &crate::moments_upstream::MomentsRequest,
    ) -> Result<crate::moments_upstream::MomentsReply> {
        use crate::moments_upstream::{MomentsReply, MomentsRequest};
        self.asked.lock().unwrap().push(request.clone());
        let feed = self.feed.lock().unwrap().clone();
        let album = self.album.lock().unwrap().clone();
        let detail = self.detail.lock().unwrap().clone();
        match (request, feed, album, detail) {
            (MomentsRequest::Timeline(_), Some(page), _, _) => {
                return Ok(MomentsReply::Timeline(page))
            }
            (MomentsRequest::UserPage(_), _, Some(page), _) => {
                return Ok(MomentsReply::UserPage(page, Default::default()))
            }
            (MomentsRequest::ObjectDetail(_), _, _, Some(object)) => {
                return Ok(MomentsReply::ObjectDetail(Some(Box::new(object))))
            }
            _ => {}
        }
        Err(wechat_protocol::ServiceRejected::new(
            wechat_protocol::Service::NativeEnvelope,
            wechat_protocol::ServiceRejected::SESSION_REJECTED,
        )
        .into())
    }
    fn public_media_http(&self) -> Option<Arc<dyn wechat_protocol::transport::HttpTransport>> {
        Some(Arc::new(MomentsTestHttp {
            png: self.http.clone(),
            channels_video: self.channels_video.clone(),
        }))
    }
    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        post: &wechat_protocol::ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<wechat_protocol::ChannelsMedia> {
        checkpoint()?;
        self.channels_asked
            .lock()
            .unwrap()
            .push((post.object_id, post.nonce.clone()));
        if let Some(error) = self.channels_error.lock().unwrap().clone() {
            anyhow::bail!("{error}");
        }
        let len = self
            .channels_video
            .lock()
            .unwrap()
            .as_ref()
            .context("channels_video_missing")?
            .len() as u64;
        Ok(wechat_protocol::ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=moments",
            "&token=tok",
            0,
            Some(len),
        ))
    }
}

/// The fixture with `server` as the upstream, and the account connected.
fn fixture_with(server: Arc<MomentsServer>) -> (tempfile::TempDir, Arc<Core>) {
    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, server).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (temporary, core)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_rejected_at_the_envelope_signs_the_account_out() {
    let (_temporary, core) = fixture_with(Arc::default());
    let error = core
        .moments_page("one", MomentQuery::new(None, None, None).unwrap())
        .await
        .err()
        .unwrap();
    // The Moments code added inside stays in the chain; the outermost is
    // the declared auth error.
    assert!(codes::AUTH_REQUIRED.is(&error), "{error:#}");
    assert!(codes::MOMENTS_REQUEST_FAILED.is_in(&error));
    assert!(core.store.runtime("one", "logged-out").unwrap().is_some());
    assert_eq!(core.account_status("one").unwrap()["authenticated"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_photo_that_will_not_be_cached_needs_no_profile_writes() {
    let server = Arc::new(MomentsServer::default());
    let (_temporary, core) = fixture_with(server.clone());
    let id = BIG + 7;
    let xml = "<TimelineObject><username>wxid_friend</username><contentDesc>photo</contentDesc>\
               <ContentObject><contentStyle>1</contentStyle><mediaList><media><id>1</id><type>2</type>\
               <url type=\"1\">http://mmsns.qpic.cn/mmsns/sample/0</url>\
               <thumb type=\"1\">http://mmsns.qpic.cn/mmsns/sample/150</thumb></media></mediaList>\
               </ContentObject></TimelineObject>";
    let staged = wechat_profile::stage_moment(
        &MomentObject {
            id,
            create_time: 1_790_000_000,
            object_desc: xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    wechat_profile::apply_moment(&location, &keys, &staged, &options).unwrap();
    // Profile writes are turned off.
    core.store
        .clear_runtime("one", "profile-write-binding")
        .unwrap();
    // With the image key the photo would be cached: refused before any
    // download.
    let error = core
        .moment_media("one", &id.to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::PROFILE_WRITES_NOT_ENABLED.is_in(&error), "{error:#}");
    let requests = || {
        server
            .http
            .requests
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    assert_eq!(requests(), 0);
    // Without the image key it is served as downloaded, without writes.
    let path = core.store.keys_file("one").unwrap().unwrap();
    let mut keys = wechat_profile::KeyFile::load(&path).unwrap();
    keys.image_dat = None;
    let without = path.with_file_name("profile-keys-without-image-key.json");
    keys.write_new(&without).unwrap();
    core.store.set_keys_file("one", &without).unwrap();
    let media = core
        .moment_media("one", &id.to_string(), 0, false)
        .await
        .unwrap();
    assert_eq!(requests(), 1);
    assert_eq!(media.bytes, png());
    assert_eq!(media.media_type, "image/png");
}

/// Store a friend's post whose `<ContentObject>` holds `content`.
fn store_post(core: &Arc<Core>, id: u64, content: &str) {
    let xml = format!(
        "<TimelineObject><username>wxid_friend</username><contentDesc>shared</contentDesc>\
         <ContentObject>{content}</ContentObject></TimelineObject>"
    );
    let staged = wechat_profile::stage_moment(
        &MomentObject {
            id,
            create_time: 1_790_000_000,
            object_desc: xml.into_bytes(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    wechat_profile::apply_moment(&location, &keys, &staged, &options).unwrap();
}

/// A photo item with a thumbnail on the Moments host and a full photo on
/// the article host; with `thumb` false, only a full photo on the Moments
/// host.
fn cover(n: u32, thumb: bool) -> String {
    let addresses = if thumb {
        format!(
            "<url type=\"1\">http://mmbiz.qpic.cn/mmbiz_jpg/cover{n}/0?wx_fmt=jpeg</url>\
             <thumb type=\"1\">http://mmsns.qpic.cn/sns/cover{n}/150</thumb>"
        )
    } else {
        format!("<url type=\"1\">http://mmsns.qpic.cn/sns/cover{n}/0</url>")
    };
    format!(
        "<media><id>{n}</id><type>2</type>{addresses}\
         <size width=\"900\" height=\"500\" totalSize=\"40000\"/></media>"
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_card_offers_only_its_thumbnail() {
    let server = Arc::new(MomentsServer::default());
    let (_temporary, core) = fixture_with(server.clone());
    let (link, photos, bare) = (BIG + 11, BIG + 12, BIG + 13);
    let page = "<title>Article</title><contentUrl>https://mp.weixin.qq.com/s/sample</contentUrl>";
    store_post(
        &core,
        link,
        &format!(
            "<contentStyle>3</contentStyle>{page}<mediaList>{}</mediaList>",
            cover(1, true)
        ),
    );
    // An Official Account photo post, which the official client shows in
    // full.
    store_post(
        &core,
        photos,
        &format!(
            "<contentStyle>3</contentStyle>{page}<mediaList>{}{}</mediaList>\
             <mmreadershare><itemshowtype>8</itemshowtype><piccount>2</piccount></mmreadershare>",
            cover(2, true),
            cover(3, true)
        ),
    );
    store_post(
        &core,
        bare,
        &format!(
            "<contentStyle>5</contentStyle>{page}<mediaList>{}</mediaList>",
            cover(4, false)
        ),
    );
    let urls = || server.http.urls.lock().unwrap().clone();
    // A missing item stays unavailable.
    let error = core
        .moment_media("one", &link.to_string(), 5, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_MEDIA_UNAVAILABLE.is(&error), "{error:#}");
    // The full photo of a share card: refused without a request.
    for id in [link, bare] {
        let error = core
            .moment_media("one", &id.to_string(), 0, false)
            .await
            .err()
            .unwrap();
        assert!(codes::MOMENT_MEDIA_FULL_NOT_OFFERED.is(&error), "{error:#}");
    }
    assert!(urls().is_empty());
    assert!(server.asked.lock().unwrap().is_empty());
    // Its thumbnail, from `<thumb>`; or from `<url>` when it has none, as
    // the official client shows it.
    for id in [link, bare] {
        let media = core
            .moment_media("one", &id.to_string(), 0, true)
            .await
            .unwrap();
        assert_eq!(media.bytes, png());
    }
    // The Official Account photo post's full photo is downloaded.
    core.moment_media("one", &photos.to_string(), 0, false)
        .await
        .unwrap();
    assert_eq!(
        urls(),
        [
            "https://mmsns.qpic.cn/sns/cover1/150",
            "https://mmsns.qpic.cn/sns/cover4/0",
            "https://mmbiz.qpic.cn/mmbiz_jpg/cover2/0?wx_fmt=jpeg",
        ]
    );
    // A share card's full photo already in the cache is served from it.
    let post = core.stored_moment("one", link).await.unwrap().unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    wechat_profile::apply_moment_media(
        &location,
        &keys,
        &post,
        0,
        wechat_profile::MomentMediaVariant::Full,
        &png(),
        &options,
    )
    .unwrap();
    let cached = core
        .moment_media("one", &link.to_string(), 0, false)
        .await
        .unwrap();
    assert_eq!(cached.bytes, png());
    assert_eq!(urls().len(), 3);
    // The listing says which items offer their full file.
    let full = |id: u64| {
        let core = core.clone();
        async move {
            let moment = core.moment("one", &id.to_string(), false).await.unwrap();
            moment.media.iter().map(|m| m.full).collect::<Vec<_>>()
        }
    };
    assert_eq!(full(link).await, [false]);
    assert_eq!(full(bare).await, [false]);
    assert_eq!(full(photos).await, [true, true]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_older_page_is_read_from_wechat_only_with_refresh() {
    let t = |n: u64| BIG + n;
    let text =
        "<TimelineObject><username>wxid_friend</username><contentDesc>refreshed</contentDesc>\
                </TimelineObject>";
    let server = Arc::new(MomentsServer::default());
    *server.feed.lock().unwrap() = Some(wechat_protocol::moments::TimelinePage {
        objects: vec![server_post(t(4), text), server_post(t(3), text)],
        ..Default::default()
    });
    *server.album.lock().unwrap() = Some(wechat_protocol::moments::UserPage::default());
    let (_temporary, core) = fixture_with(server.clone());
    store_page(&core, &[t(5), t(4), t(3), t(2), t(1)]);
    let page = |author: Option<&str>, before: u64, refresh: bool| {
        let before = before.to_string();
        MomentQuery::new(author, Some(&before), Some(2))
            .unwrap()
            .with_refresh(refresh)
    };
    let asked = || server.asked.lock().unwrap().clone();
    // Stored and continuous: served from the profile without a request.
    let stored = core
        .moments_page("one", page(None, t(5), false))
        .await
        .unwrap();
    assert!(asked().is_empty());
    assert_eq!(stored.items[0].text, format!("post {}", t(4)));
    // With refresh: read from WeChat below `before`, written with the window
    // rules, then served from the profile.
    let read = core
        .moments_page("one", page(None, t(5), true))
        .await
        .unwrap();
    let requests = asked();
    let [crate::moments_upstream::MomentsRequest::Timeline(request)] = requests.as_slice() else {
        panic!("one feed request expected");
    };
    assert_eq!(request.max_id, t(5));
    assert!(request.first_page_md5.is_empty());
    let texts: Vec<_> = read.items.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["refreshed", "refreshed"]);
    assert_eq!(read.next, Some(t(3).to_string()));
    // An album end remembered at the anchor settles the page without a
    // request, unless the page is refreshed.
    let album = MomentTimeline::Album("wxid_friend".into());
    store_list(&core, &album, &[t(9), t(8)]);
    core.remember_moments("one", |m| {
        m.ends.insert(
            "wxid_friend".into(),
            ListEnd {
                below: t(8),
                notice: Some("footer".into()),
            },
        );
    });
    let ended = core
        .moments_page("one", page(Some("wxid_friend"), t(8), false))
        .await
        .unwrap();
    assert_eq!(asked().len(), 1);
    assert_eq!(ended.notice.as_deref(), Some("footer"));
    core.moments_page("one", page(Some("wxid_friend"), t(8), true))
        .await
        .unwrap();
    let requests = asked();
    let Some(crate::moments_upstream::MomentsRequest::UserPage(request)) = requests.get(1) else {
        panic!("an album request expected");
    };
    assert_eq!(
        (request.username.as_str(), request.max_id),
        ("wxid_friend", t(8))
    );
}

fn minimal_mp4() -> Vec<u8> {
    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }
    [
        atom(b"ftyp", b"isom\0\0\0\0"),
        atom(b"moov", &[0; 8]),
        atom(b"mdat", &[1; 16]),
    ]
    .concat()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_posts_expose_media_and_live_status_across_list_detail_and_refresh() {
    let t = |n: u64| BIG + 100 + n;
    let playable_content = concat!(
        "<contentStyle>28</contentStyle><finderFeed>",
        "<objectId>18446744073709551000</objectId>",
        "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor dusk</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>https://finder.invalid/playable.jpg</coverUrl>",
        "<width>1080</width><height>1920</height><videoPlayDuration>96</videoPlayDuration>",
        "</media></mediaList></finderFeed>",
    );
    let cover_only_content = concat!(
        "<contentStyle>28</contentStyle><finderFeed>",
        "<feedType>2</feedType><nickname>Gallery</nickname><desc>Photo set</desc>",
        "<mediaCount>2</mediaCount><mediaList><media><mediaType>2</mediaType>",
        "<coverUrl>https://finder.invalid/photos.jpg</coverUrl>",
        "<width>720</width><height>960</height></media></mediaList></finderFeed>",
    );
    let live_content = concat!(
        "<contentStyle>34</contentStyle><finderLive>",
        "<finderLiveID>14539281726354910283</finderLiveID><nickname>Host</nickname>",
        "<desc>Evening set</desc><liveStatus>1</liveStatus></finderLive>",
    );
    let server = Arc::new(MomentsServer::default());
    let fresh_xml = format!(
        "<TimelineObject><username>wxid_friend</username><contentDesc>fresh</contentDesc>\
         <ContentObject>{playable_content}</ContentObject></TimelineObject>"
    );
    *server.detail.lock().unwrap() = Some(server_post(t(10), &fresh_xml));
    let (_temporary, core) = fixture_with(server);

    // Seed a stored feed page containing playable Channels, cover-only Channels, and Channels live.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core
        .write_options("one", "moments-channels-fixture")
        .unwrap();
    let rows: Vec<_> = [
        (t(5), "<contentStyle>2</contentStyle>"),
        (t(4), playable_content),
        (t(3), cover_only_content),
        (t(2), live_content),
    ]
    .into_iter()
    .map(|(id, content)| {
        let xml = format!(
            "<TimelineObject><username>wxid_friend</username><contentDesc>post</contentDesc>\
             <ContentObject>{content}</ContentObject></TimelineObject>"
        );
        wechat_profile::stage_moment(
            &MomentObject {
                id,
                create_time: 1_790_000_000,
                object_desc: xml.into_bytes(),
                ..Default::default()
            },
            true,
        )
        .unwrap()
    })
    .collect();
    wechat_profile::apply_moments_page(&location, &keys, &MomentTimeline::Feed, 0, &rows, &options)
        .unwrap();

    let before = t(5).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 3);

    // Playable Channels video in list & cached detail.
    let playable = &page.items[0];
    assert_eq!(playable.kind, crate::MomentKind::Channels);
    assert_eq!(playable.media.len(), 1);
    assert_eq!(playable.media[0].kind, crate::MomentMediaKind::Video);
    assert!(playable.media[0].full);
    assert_eq!(
        (
            playable.media[0].width,
            playable.media[0].height,
            playable.media[0].duration_seconds
        ),
        (Some(1080), Some(1920), Some(96.0))
    );
    let cached_detail = core.moment("one", &t(4).to_string(), false).await.unwrap();
    assert_eq!(cached_detail.media.len(), 1);
    assert_eq!(cached_detail.media[0].kind, crate::MomentMediaKind::Video);
    assert!(cached_detail.media[0].full);

    // Cover-only Channels post in list.
    let cover_only = &page.items[1];
    assert_eq!(cover_only.kind, crate::MomentKind::Channels);
    assert_eq!(cover_only.media.len(), 1);
    assert_eq!(cover_only.media[0].kind, crate::MomentMediaKind::Image);
    assert!(!cover_only.media[0].full);

    // Channels live status in list & detail.
    let live = &page.items[2];
    assert_eq!(live.kind, crate::MomentKind::ChannelsLive);
    assert_eq!(
        live.share.as_ref().unwrap().live_status,
        Some(crate::ChannelsLiveStatus::Live)
    );

    // Fresh server read (`refresh=true`) stages and exposes Channels media identically.
    let refreshed = core.moment("one", &t(10).to_string(), true).await.unwrap();
    assert_eq!(refreshed.kind, crate::MomentKind::Channels);
    assert_eq!(refreshed.media.len(), 1);
    assert_eq!(refreshed.media[0].kind, crate::MomentMediaKind::Video);
    assert!(refreshed.media[0].full);
    assert_eq!(refreshed.media[0].duration_seconds, Some(96.0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_media_serves_cover_and_video_on_demand_without_writing_official_cache() {
    let server = Arc::new(MomentsServer::default());
    *server.channels_video.lock().unwrap() = Some(minimal_mp4());
    let (_temporary, core) = fixture_with(server.clone());

    let (playable, cover_only, private_cover, bad_scheme) =
        (BIG + 201, BIG + 202, BIG + 203, BIG + 204);
    store_post(
        &core,
        playable,
        concat!(
            "<contentStyle>28</contentStyle><finderFeed>",
            "<objectId>18446744073709551000</objectId>",
            "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>Clip</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<coverUrl>http://finder.invalid/playable-cover.png</coverUrl>",
            "<width>1080</width><height>1920</height><videoPlayDuration>96</videoPlayDuration>",
            "</media></mediaList></finderFeed>",
        ),
    );
    store_post(
        &core,
        cover_only,
        concat!(
            "<contentStyle>28</contentStyle><finderFeed>",
            "<feedType>2</feedType><nickname>Gallery</nickname><desc>Photos</desc>",
            "<mediaCount>2</mediaCount><mediaList><media><mediaType>2</mediaType>",
            "<coverUrl>https://finder.invalid/cover-only.png</coverUrl>",
            "</media></mediaList></finderFeed>",
        ),
    );
    store_post(
        &core,
        private_cover,
        concat!(
            "<contentStyle>28</contentStyle><finderFeed><nickname>Bad</nickname>",
            "<desc>Private</desc><mediaList><media>",
            "<coverUrl>http://127.0.0.1/secret.png</coverUrl></media></mediaList></finderFeed>",
        ),
    );
    store_post(
        &core,
        bad_scheme,
        concat!(
            "<contentStyle>28</contentStyle><finderFeed><nickname>Bad</nickname>",
            "<desc>File</desc><mediaList><media>",
            "<coverUrl>file:///etc/passwd</coverUrl></media></mediaList></finderFeed>",
        ),
    );

    // Invalid / private cover URLs fail closed without contacting HTTP.
    for id in [private_cover, bad_scheme] {
        let error = core
            .moment_media("one", &id.to_string(), 0, true)
            .await
            .err()
            .unwrap();
        assert!(codes::MOMENT_MEDIA_UNAVAILABLE.is(&error), "{error:#}");
    }
    assert!(server.http.urls.lock().unwrap().is_empty());

    // Cover-only Channels post refuses full without contacting WeChat or HTTP.
    let error = core
        .moment_media("one", &cover_only.to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_MEDIA_FULL_NOT_OFFERED.is(&error), "{error:#}");
    assert!(server.http.urls.lock().unwrap().is_empty());
    assert!(server.channels_asked.lock().unwrap().is_empty());

    // Valid cover is upgraded to HTTPS and served as verified image.
    let cover = core
        .moment_media("one", &playable.to_string(), 0, true)
        .await
        .unwrap();
    assert_eq!(cover.bytes, png());
    assert_eq!(cover.media_type, "image/png");
    assert_eq!(cover.source_database, "download");
    assert_eq!(cover.source_table, "moments_channels");
    assert_eq!(
        *server.http.urls.lock().unwrap(),
        vec!["https://finder.invalid/playable-cover.png"]
    );

    // Playable Channels post serves MP4 on demand via `fetch_channels_video`.
    let video = core
        .moment_media("one", &playable.to_string(), 0, false)
        .await
        .unwrap();
    assert_eq!(video.bytes, minimal_mp4());
    assert_eq!(video.media_type, "video/mp4");
    assert_eq!(video.source_database, "download");
    assert_eq!(video.source_table, "moments_channels");
    assert_eq!(
        *server.channels_asked.lock().unwrap(),
        vec![(
            18_446_744_073_709_551_000,
            "12345678901234567890_0_38_12_4".to_owned()
        )]
    );

    // Corrupt or non-image cover bytes map to `moments_media_integrity_failed` (never 500).
    for bad_bytes in [
        b"not-a-valid-image".as_slice(),
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\x00IEND\xae\x42\x60\x82".as_slice(),
    ] {
        *server.http.body_override.lock().unwrap() = Some(bad_bytes.to_vec());
        let bad_cover = core
            .moment_media("one", &playable.to_string(), 0, true)
            .await
            .err()
            .unwrap();
        assert!(
            codes::MOMENTS_MEDIA_INTEGRITY_FAILED.is(&bad_cover),
            "{bad_cover:#}"
        );
    }
    *server.http.body_override.lock().unwrap() = None;

    // Oversized Channels video maps to `moments_media_too_large`.
    *server.channels_error.lock().unwrap() = Some("channels_media_too_large".into());
    let too_large = core
        .moment_media("one", &playable.to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(
        codes::MOMENTS_MEDIA_TOO_LARGE.is(&too_large),
        "{too_large:#}"
    );
    *server.channels_error.lock().unwrap() = None;

    // Malformed non-MP4 payload from upstream fails container validation.
    *server.channels_video.lock().unwrap() = Some(b"not-an-mp4".to_vec());
    let bad = core
        .moment_media("one", &playable.to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENTS_MEDIA_INTEGRITY_FAILED.is(&bad), "{bad:#}");

    // Neither cover nor video writes unknown files into official `cache/Sns/`.
    let (location, _) = core.profile_location_keys("one").unwrap();
    assert!(!location.root().join("cache").exists());
}

/// A user's own place has the device's position; WeChat's places are shifted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stored_place_id_decides_whether_a_position_is_converted() {
    let (_temporary, core) = fixture();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-fixture").unwrap();
    let rows = [
        (BIG + 3, "qqmap_1"),
        (BIG + 2, "qqmap_1"),
        (BIG + 1, "UgcPoiEx_1"),
    ]
    .map(|(id, place)| {
        let xml = format!(
            "<TimelineObject><username>wxid_friend</username><contentDesc>x</contentDesc>\
             <location poiClassifyId=\"{place}\" poiName=\"Place\" city=\"City\" \
             latitude=\"39.913345\" longitude=\"116.38405\"/>\
             <ContentObject><type>2</type></ContentObject></TimelineObject>"
        );
        let object = MomentObject {
            id,
            create_time: 1_790_000_000,
            object_desc: xml.into_bytes(),
            ..Default::default()
        };
        wechat_profile::stage_moment(&object, true).unwrap()
    });
    wechat_profile::apply_moments_page(&location, &keys, &MomentTimeline::Feed, 0, &rows, &options)
        .unwrap();
    let query = MomentQuery {
        timeline: MomentTimeline::Feed,
        before: Some(BIG + 3),
        limit: 10,
        refresh: false,
        pinned: false,
        search: None,
    };
    let page = core.moments_page("one", query).await.unwrap();
    assert_eq!(page.items.len(), 2);
    for listed in page.items {
        let read = core.moment("one", &listed.id, false).await.unwrap();
        for place in [listed.location, read.location] {
            let place = place.unwrap();
            let own = listed.id == (BIG + 1).to_string();
            assert_eq!(place.latitude == place.wechat_latitude, own, "{place:?}");
        }
    }
}
