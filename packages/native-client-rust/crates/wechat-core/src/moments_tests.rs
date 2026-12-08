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

#[test]
fn page_requests_are_checked_before_any_read() {
    for (author, before, limit) in [
        (Some("bad id"), None, None),
        (None, Some("abc"), None),
        (None, Some("0"), None),
        (None, Some("18446744073709551616"), None),
        (None, None, Some(0)),
        (None, None, Some(101)),
    ] {
        let error = MomentQuery::new(author, before, limit).err().unwrap();
        assert!(
            codes::INVALID_MOMENTS_REQUEST.is(&error),
            "{author:?} {before:?} {limit:?}"
        );
    }
    assert!(MomentQuery::new(Some("wxid_friend"), Some("18446744073709551615"), Some(100)).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuous_stored_rows_are_served_without_the_server() {
    let (_temporary, core) = fixture();
    let t = |n: u64| BIG + n;
    store_page(&core, &[t(5), t(4), t(3), t(2), t(1)]);
    let before = t(5).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(2)).unwrap(),
        )
        .await
        .unwrap();
    let ids: Vec<_> = page.items.iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, [t(4).to_string(), t(3).to_string()]);
    assert_eq!(page.next, Some(t(3).to_string()));
    assert_eq!(page.items[0].text, format!("post {}", t(4)));
    assert_eq!(page.items[0].author_name.as_deref(), Some("Friend"));
    // The last stored row marks a gap: the page stops there and points at it.
    let before = t(3).to_string();
    let page = core
        .moments_page(
            "one",
            MomentQuery::new(None, Some(&before), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next, Some(t(1).to_string()));
    // A stored post is read without the server.
    let post = core.moment("one", &t(2).to_string(), false).await.unwrap();
    assert_eq!(post.kind, crate::MomentKind::Text);
    assert!(codes::INVALID_MOMENTS_REQUEST.is(&core
        .moment("one", "x", false)
        .await
        .err()
        .unwrap()));
    // A stored post without that media item has nothing to serve.
    let error = core
        .moment_media("one", &t(2).to_string(), 0, false)
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENT_MEDIA_UNAVAILABLE.is(&error));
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
    asked: std::sync::Mutex<Vec<crate::moments_upstream::MomentsRequest>>,
}

#[derive(Default)]
struct PngServer {
    requests: std::sync::atomic::AtomicUsize,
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
        _: wechat_protocol::transport::HttpRequest,
    ) -> wechat_protocol::transport::TransportFuture<
        'a,
        Result<wechat_protocol::transport::HttpResponse>,
    > {
        self.requests
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            Ok(wechat_protocol::transport::HttpResponse {
                status: 200,
                headers: vec![],
                body: png(),
            })
        })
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
        match (request, feed, album) {
            (MomentsRequest::Timeline(_), Some(page), _) => {
                return Ok(MomentsReply::Timeline(page))
            }
            (MomentsRequest::UserPage(_), _, Some(page)) => {
                return Ok(MomentsReply::UserPage(page))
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
        Some(self.http.clone())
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_moment_validates_sends_and_stores_rich_cards() {
    struct PostUpstream {
        captured_xml: std::sync::Mutex<Vec<String>>,
        next_id: std::sync::atomic::AtomicU64,
    }
    impl crate::upstream::Upstream for PostUpstream {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn moments(
            &self,
            _: &mut AccountState,
            request: &crate::moments_upstream::MomentsRequest,
        ) -> Result<crate::moments_upstream::MomentsReply> {
            match request {
                crate::moments_upstream::MomentsRequest::Post(post) => {
                    let xml = wechat_protocol::moments::build_timeline_xml(post)?;
                    self.captured_xml.lock().unwrap().push(xml.clone());
                    let id = self
                        .next_id
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(crate::moments_upstream::MomentsReply::Post(Box::new(
                        wechat_protocol::moments::SnsObject {
                            id,
                            username: post.username.clone(),
                            nickname: "Tester".into(),
                            create_time: post.create_time,
                            object_desc: xml.into_bytes(),
                            ..Default::default()
                        },
                    )))
                }
                _ => anyhow::bail!("unexpected request"),
            }
        }
    }

    let temporary = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temporary.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let upstream = Arc::new(PostUpstream {
        captured_xml: std::sync::Mutex::new(Vec::new()),
        next_id: std::sync::atomic::AtomicU64::new(BIG + 500),
    });
    let core = Core::with_upstream(store, None, upstream.clone()).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();

    // Invalid URL rejected with INVALID_MOMENTS_REQUEST before upstream
    let bad = core
        .post_moment(
            "one",
            MomentPostRequest {
                caption: None,
                content: MomentPostContent::Link {
                    title: "Bad".into(),
                    description: None,
                    url: "ftp://example.com/file".into(),
                    thumb_url: None,
                    source_name: None,
                },
                location: None,
                visibility: None,
                mentions: None,
                client_id: None,
            },
        )
        .await
        .err()
        .unwrap();
    assert!(codes::INVALID_MOMENTS_REQUEST.is_in(&bad), "{bad:#}");
    assert!(upstream.captured_xml.lock().unwrap().is_empty());

    // Valid link, Channels video, and music post
    for req in [
        MomentPostRequest {
            caption: Some("Check this article".into()),
            content: MomentPostContent::Article {
                title: "Weekly Notes".into(),
                digest: Some("Short digest".into()),
                url: "https://mp.weixin.qq.com/s?__biz=MzA=&mid=1&idx=1&sn=abc".into(),
                cover_url: Some("https://example.com/cover.jpg".into()),
                source_username: Some("gh_pub".into()),
                source_name: Some("Pub".into()),
            },
            location: None,
            visibility: Some(MomentPostVisibility::Private),
            mentions: None,
            client_id: Some("cid_article".into()),
        },
        MomentPostRequest {
            caption: Some("Great video".into()),
            content: MomentPostContent::ChannelsVideo {
                object_id: "obj_99".into(),
                object_nonce_id: "nonce_99".into(),
                nickname: Some("Creator".into()),
                username: None,
                avatar: None,
                desc: Some("Clip".into()),
                cover_url: None,
                media_url: None,
                width: None,
                height: None,
                duration: None,
            },
            location: None,
            visibility: None,
            mentions: None,
            client_id: Some("cid_channels".into()),
        },
        MomentPostRequest {
            caption: Some("Listening".into()),
            content: MomentPostContent::Music {
                title: "Track 1".into(),
                singer: Some("Band".into()),
                web_url: Some("https://example.com/track".into()),
                data_url: Some("https://example.com/track.mp3".into()),
                low_band_url: None,
                cover_url: None,
                app_id: None,
            },
            location: None,
            visibility: None,
            mentions: None,
            client_id: Some("cid_music".into()),
        },
    ] {
        let posted = core.post_moment("one", req).await.unwrap();
        let stored = core.moment("one", &posted.id, false).await.unwrap();
        assert_eq!(stored.id, posted.id);
    }

    let xmls = upstream.captured_xml.lock().unwrap();
    assert_eq!(xmls.len(), 3);
    assert!(xmls[0].contains("<mmreadershare>"));
    assert!(xmls[1].contains("<finderFeed>"));
    assert!(xmls[2].contains("<musicInfo>"));
}
