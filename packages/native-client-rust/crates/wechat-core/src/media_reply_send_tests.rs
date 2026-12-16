//! End-to-end tests for photo, video, batch and sticker replies (`<extcommoninfo><refermsg>`):
//! upstream wire options, official profile projection, combined media-group + reply first items,
//! idempotent replay after original recall, and refusals.
use super::*;
use crate::{
    media::send::tests::png,
    upstream::{media::MediaTransport, Upstream, UpstreamKind},
    QuoteSendReference, StickerSendKind, StickerSendRequest, StickerSendSource,
};
use md5::Md5;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use wechat_protocol::{
    media::{DownloadReceipt, DownloadedMedia, PreparedUpload, PreparedVariant},
    media_send::{MediaGroup, MediaQuote, MediaSendResult, SendStatus},
    protobuf as p,
    transport::{
        AsyncByteStream, Clock, HttpRequest, HttpResponse, HttpTransport, ProtocolTransport,
        StreamTransport, TransportError, TransportFuture,
    },
};

const PEER: &str = "filehelper";
const QUOTED_SERVER_ID: &str = "9000000000000000101";
const QUOTED_CREATE_TIME: u64 = 1_765_785_600;
const GIF: &[u8] = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");

#[derive(Clone, Debug)]
struct RecordedSubmission {
    destination: String,
    group: Option<MediaGroup>,
    quote: Option<MediaQuote>,
    kind: &'static str,
}

struct ReplyTestUpstream {
    objects: Mutex<HashMap<(String, u32), Vec<u8>>>,
    submissions: Mutex<Vec<RecordedSubmission>>,
    next_server_id: AtomicU64,
    fail_next_route: AtomicBool,
    public_http_body: Mutex<Option<Vec<u8>>>,
    public_http_calls: AtomicUsize,
}

impl ReplyTestUpstream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            objects: Mutex::new(HashMap::new()),
            submissions: Mutex::new(vec![]),
            next_server_id: AtomicU64::new(9_000_000_000_000_000_200),
            fail_next_route: AtomicBool::new(false),
            public_http_body: Mutex::new(None),
            public_http_calls: AtomicUsize::new(0),
        })
    }

    fn store_object(
        &self,
        prepared: &PreparedUpload,
        quality: MediaQuality,
        variant: Option<&PreparedVariant>,
        dimensions: Option<(u32, u32)>,
    ) -> Result<UploadedMedia> {
        let (encrypted, size, md5, sha256) = match variant {
            Some(v) => (&v.encrypted, v.plaintext_bytes, &v.md5, &v.sha256),
            None => (
                &prepared.encrypted,
                prepared.plaintext_bytes,
                &prepared.md5,
                &prepared.sha256,
            ),
        };
        let plain = wechat_protocol::media::decrypt_cdn(encrypted, &prepared.aes_key)?;
        let file_id = format!("reply-test-{}-{}", prepared.file_key, quality.filetype());
        self.objects
            .lock()
            .unwrap()
            .insert((file_id.clone(), quality.filetype()), plain);
        Ok(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id,
                aes_key: prepared.aes_key.clone(),
                quality,
                expected_bytes: Some(u64::from(size)),
                expected_md5: Some(md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: size,
            md5: md5.clone(),
            sha256: sha256.clone(),
            file_name: prepared.file_name.clone(),
            width: dimensions.map(|d| d.0),
            height: dimensions.map(|d| d.1),
        })
    }
}

struct ReplyTestTransport(Arc<ReplyTestUpstream>);

impl MediaTransport for ReplyTestTransport {
    fn download(
        &self,
        descriptor: &MediaDescriptor,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<DownloadedMedia> {
        let bytes = self
            .0
            .objects
            .lock()
            .unwrap()
            .get(&(descriptor.file_id.clone(), descriptor.quality.filetype()))
            .cloned()
            .context("missing_test_object")?;
        let md5 = format!("{:x}", Md5::digest(&bytes));
        Ok(DownloadedMedia {
            sha256: digest(&bytes),
            md5,
            bytes,
            requested_quality: descriptor.quality,
            substituted_filetype: None,
            picture_format: None,
            advertised_size_matches: Some(true),
        })
    }

    fn download_to(
        &self,
        descriptor: &MediaDescriptor,
        progress: crate::upstream::media::Progress<'_>,
        sink: &mut (dyn std::io::Write + Send),
    ) -> Result<DownloadReceipt> {
        let (bytes, receipt) = self.download(descriptor, progress)?.into_parts();
        sink.write_all(&bytes)?;
        Ok(receipt)
    }

    fn upload(
        &self,
        prepared: &PreparedUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedMedia> {
        self.0.store_object(prepared, prepared.kind, None, None)
    }

    fn upload_image(
        &self,
        prepared: &PreparedImageUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedImage> {
        Ok(UploadedImage {
            original: Some(self.0.store_object(
                &prepared.original,
                MediaQuality::Original,
                None,
                Some((prepared.width, prepared.height)),
            )?),
            standard: self.0.store_object(
                &prepared.original,
                MediaQuality::Standard,
                Some(&prepared.standard),
                Some((prepared.standard.width, prepared.standard.height)),
            )?,
            thumbnail: self.0.store_object(
                &prepared.original,
                MediaQuality::Thumbnail,
                Some(&prepared.thumbnail),
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            )?,
        })
    }

    fn upload_video(
        &self,
        prepared: &PreparedVideoUpload,
        _: crate::upstream::media::Progress<'_>,
    ) -> Result<UploadedVideo> {
        Ok(UploadedVideo {
            video: self
                .0
                .store_object(&prepared.video, MediaQuality::Video, None, None)?,
            thumbnail: self.0.store_object(
                &prepared.video,
                MediaQuality::Thumbnail,
                Some(&prepared.thumbnail),
                Some((prepared.thumbnail.width, prepared.thumbnail.height)),
            )?,
            original: None,
        })
    }
}

struct ReplyPublicHttp(Arc<ReplyTestUpstream>);
impl HttpTransport for ReplyPublicHttp {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.0.public_http_calls.fetch_add(1, Ordering::SeqCst);
        let body = self.0.public_http_body.lock().unwrap().clone();
        Box::pin(async move {
            match body {
                Some(body) => Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body,
                }),
                None => Err(anyhow::Error::new(TransportError::Disconnected)),
            }
        })
    }
}

struct ReplyShortLinkHttp(Arc<AtomicUsize>);
impl HttpTransport for ReplyShortLinkHttp {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(anyhow::Error::new(TransportError::Disconnected)) })
    }
}

struct CountingStreams(Arc<AtomicUsize>);
impl StreamTransport for CountingStreams {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(anyhow::Error::new(TransportError::Disconnected)) })
    }
}

struct FixedClock;
impl Clock for FixedClock {
    fn monotonic_ms(&self) -> u64 {
        100
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_765_785_600_000)
    }
}

struct ShortLinkFallbackUpstream {
    calls: Arc<AtomicUsize>,
}

impl Upstream for Arc<ShortLinkFallbackUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn uses_account_owner(&self) -> bool {
        true
    }

    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        Some(ProtocolTransport::new(
            Arc::new(CountingStreams(self.calls.clone())),
            Arc::new(ReplyShortLinkHttp(self.calls.clone())),
            Arc::new(FixedClock),
        ))
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(ReplyShortLinkHttp(self.calls.clone())))
    }
}

impl Upstream for Arc<ReplyTestUpstream> {
    fn kind(&self) -> UpstreamKind {
        UpstreamKind::Native
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(Arc::new(ReplyPublicHttp(self.clone())))
    }

    fn media_transport_route(
        &self,
        _: &mut wechat_protocol::AccountState,
        _: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn MediaTransport>> {
        if self.fail_next_route.swap(false, Ordering::SeqCst) {
            bail!(codes::TRANSPORT_UNAVAILABLE);
        }
        Ok(Box::new(ReplyTestTransport(self.clone())))
    }

    fn submit_media(
        &self,
        _: &mut wechat_protocol::AccountState,
        submission: MediaSubmission<'_>,
    ) -> Result<MediaSendResult> {
        let kind = match submission.body {
            MediaBody::Image(_) => "image",
            MediaBody::Video { .. } => "video",
            MediaBody::File { .. } => "file",
            MediaBody::Voice { .. } => "voice",
        };
        self.submissions.lock().unwrap().push(RecordedSubmission {
            destination: submission.destination.to_owned(),
            group: submission.group,
            quote: submission.quote,
            kind,
        });
        let server_id = self.next_server_id.fetch_add(1, Ordering::SeqCst);
        Ok(MediaSendResult {
            status: SendStatus::ServerAccepted,
            service_code: 0,
            server_message_id: Some(server_id.to_string()),
            client_id_matches: Some(true),
        })
    }
}

fn managed_reply_core_with(upstream: Arc<dyn Upstream>) -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&dir.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store, None, upstream).unwrap();
    let mut state = tests::accepted_media_state();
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
    core.test_managed_profile("one", &state).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    core.store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    (dir, core)
}

fn managed_reply_core() -> (tempfile::TempDir, Arc<Core>, Arc<ReplyTestUpstream>) {
    let upstream = ReplyTestUpstream::new();
    let (dir, core) = managed_reply_core_with(Arc::new(upstream.clone()));
    (dir, core, upstream)
}

fn seed_message(
    core: &Core,
    peer: &str,
    message_type: u32,
    content: &str,
    created_at: u64,
    server_id: &str,
    receipt: &str,
) -> QuoteSendReference {
    seed_message_with_source(
        core,
        peer,
        message_type,
        content,
        "",
        created_at,
        server_id,
        receipt,
    )
}

#[allow(clippy::too_many_arguments)]
fn seed_message_with_source(
    core: &Core,
    peer: &str,
    message_type: u32,
    content: &str,
    source: &str,
    created_at: u64,
    server_id: &str,
    receipt: &str,
) -> QuoteSendReference {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let own = core.profile_username("one").unwrap().unwrap();
    let options = core.write_options("one", receipt).unwrap();
    let mut fields = wechat_profile::RawFields::new();
    for (k, v) in [
        ("local_type", i64::from(message_type)),
        ("sort_seq", (created_at * 1000) as i64),
        ("create_time", created_at as i64),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 10),
        ("origin_source", 2),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), wechat_profile::SqlValue::Integer(v.to_string()));
    }
    fields.insert(
        "message_content".into(),
        wechat_profile::SqlValue::Text(content.into()),
    );
    fields.insert(
        "source".into(),
        wechat_profile::SqlValue::Text(source.into()),
    );
    fields.insert(
        "compress_content".into(),
        wechat_profile::SqlValue::Text(String::new()),
    );
    let projected = wechat_profile::apply_message_projection(
        &location,
        &keys,
        &wechat_profile::MessageProjection {
            peer: peer.into(),
            sender: own.clone(),
            from: own,
            to: peer.into(),
            server_message_id: server_id.into(),
            fields,
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
    QuoteSendReference {
        message_id: Some(crate::message_id(&projected.source_id).unwrap()),
        server_id: Some(server_id.into()),
    }
}

fn jpeg(size: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(size, size, |x, y| {
        image::Rgb([(x * 5) as u8, (y * 9) as u8, ((x + y) * 11) as u8])
    }))
    .write_to(&mut out, image::ImageFormat::Jpeg)
    .unwrap();
    out.into_inner()
}

async fn wait_job_done(core: &Core, id: &str) -> MediaJob {
    for _ in 0..3000 {
        let job = core.media_job("one", id).unwrap();
        let settled = !matches!(job.state.as_str(), "queued" | "running")
            && (job.kind != "send"
                || job.state != "accepted"
                || (job.result["messageIds"][0].is_string()
                    && job.result["profileProjection"] == "complete"));
        if settled {
            let _ = core.lock_media_job("one").await;
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("media job {id} did not finish");
}

fn profile_message_xml(core: &Core, message_id: &str) -> (i64, String) {
    let reader = core.profile_reader("one").unwrap();
    let own = core.profile_username("one").unwrap();
    let row = reader
        .message(&source_message_id(message_id).unwrap(), own.as_deref())
        .unwrap();
    (row.message_type, row.content.text.unwrap_or_default())
}

/// The sealed request keeps no `quote`, so a daemon whose request types reject unknown fields can
/// still read the plan after a downgrade. The plan-level `media_quote` carries the reply.
fn assert_quote_only_in_plan(core: &Core, id: &str) {
    let row = core.store.media_job("one", id).unwrap();
    let sealed = core
        .vault
        .open_record("one", &format!("media-job:{id}"), &row.payload)
        .unwrap();
    let plan: serde_json::Value = serde_json::from_slice(&sealed).unwrap();
    assert!(plan["request"].get("quote").is_none(), "{plan}");
    assert!(!plan["media_quote"].is_null(), "{plan}");
}

fn recall_message(core: &Core, peer: &str, server_id: &str) {
    core.apply_confirmed_recall_with_notice(
        "one",
        peer,
        server_id,
        Some(QUOTED_CREATE_TIME as i64 + 10),
        Some("You recalled a message"),
        "local",
        &format!("recall-test-{server_id}"),
    )
    .unwrap();
}

#[tokio::test]
async fn photo_and_video_replies_submit_media_quote_and_project_official_xml() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "original text",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-original",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();

    // 1. Photo reply runs end-to-end into the managed official profile.
    let photo_src = core
        .upload_source("one", "photo.png", "image/png", &png(64))
        .unwrap();
    let photo_job = core
        .send_media(
            "one",
            "photo-reply-1",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Image,
                source_id: photo_src.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(target.clone()),
            },
        )
        .unwrap();
    let photo_done = wait_job_done(&core, &photo_job.id).await;
    assert_eq!(photo_done.state, "accepted", "{photo_done:?}");
    let photo_msg_id = photo_done.result["messageIds"][0].as_str().unwrap();
    let (photo_type, photo_xml) = profile_message_xml(&core, photo_msg_id);
    assert_eq!(photo_type, 3);
    assert!(
        photo_xml.ends_with(&format!("{expected_quote}</msg>")),
        "{photo_xml}"
    );

    // 2. Video reply carries the quote on wire and in the projected profile row
    //    (pre-filling prepared_video_source_id so the test does not depend on ffmpeg).
    let video_src = core
        .upload_source(
            "one",
            "clip.mp4",
            "video/mp4",
            b"\0\0\0\x18ftypisomsynthetic-video",
        )
        .unwrap();
    let thumb_src = core
        .upload_source("one", "thumb.jpg", "image/jpeg", &jpeg(32))
        .unwrap();
    let guard = core.lock_account("one").await.unwrap();
    let video_job = core
        .send_media(
            "one",
            "video-reply-1",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Video,
                source_id: video_src.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: Some(thumb_src.id),
                play_seconds: Some(3),
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(target),
            },
        )
        .unwrap();
    assert_quote_only_in_plan(&core, &video_job.id);
    let mut plan = tests::saved_plan(&core, &video_job.id);
    assert_eq!(plan.media_quote, Some(expected_quote));
    plan.prepared_video_source_id = Some(video_src.id);
    core.save_send_plan("one", &video_job.id, &plan).unwrap();
    drop(guard);

    let video_done = wait_job_done(&core, &video_job.id).await;
    assert_eq!(video_done.state, "accepted", "{video_done:?}");
    let video_msg_id = video_done.result["messageIds"][0].as_str().unwrap();
    let (video_type, video_xml) = profile_message_xml(&core, video_msg_id);
    assert_eq!(video_type, 43);
    assert!(
        video_xml.ends_with(&format!("{expected_quote}</msg>")),
        "{video_xml}"
    );

    let submissions = upstream.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0].kind, "image");
    assert_eq!(submissions[0].destination, PEER);
    assert_eq!(submissions[0].group, None);
    assert_eq!(submissions[0].quote, Some(expected_quote));
    assert_eq!(submissions[1].kind, "video");
    assert_eq!(submissions[1].destination, PEER);
    assert_eq!(submissions[1].group, None);
    assert_eq!(submissions[1].quote, Some(expected_quote));
}

#[tokio::test]
async fn media_batch_attaches_quote_only_to_first_item_and_combines_with_media_group() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "batch target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-batch-target",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();

    let make_item = |name: &str| {
        let src = core
            .upload_source("one", name, "image/png", &png(64))
            .unwrap();
        MediaBatchItem {
            kind: MediaKind::Image,
            source_id: src.id,
            standard_source_id: None,
            thumbnail_source_id: None,
            play_seconds: None,
            video_quality: None,
            image_quality: None,
        }
    };

    // 1. Plain 2-item batch reply: only item 0 carries the reply reference.
    let plain_batch = core
        .send_media_batch(
            "one",
            "batch-plain-reply",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: PEER.into(),
                as_set: Some(false),
                quote: Some(target.clone()),
                items: vec![make_item("a.png"), make_item("b.png")],
            },
        )
        .unwrap();
    let plain_done = wait_job_done(&core, &plain_batch.id).await;
    assert_eq!(plain_done.state, "accepted", "{plain_done:?}");
    let plain_result: MediaBatchResult = serde_json::from_value(plain_done.result).unwrap();
    assert_eq!(plain_result.message_ids.len(), 2);
    let (_, first_plain_xml) = profile_message_xml(&core, &plain_result.message_ids[0]);
    let (_, second_plain_xml) = profile_message_xml(&core, &plain_result.message_ids[1]);
    assert!(first_plain_xml.contains("<refermsg><svrid>9000000000000000101</svrid>"));
    assert!(!second_plain_xml.contains("<extcommoninfo>"));

    // 2. 3-item set (`as_set: true`) reply: item 0 combines <refermsg> + <groupinfo> +
    //    <media_expire_at> inside one <extcommoninfo>; items 1 and 2 carry only the set.
    let set_batch = core
        .send_media_batch(
            "one",
            "batch-set-reply",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: PEER.into(),
                as_set: Some(true),
                quote: Some(target),
                items: vec![make_item("c.png"), make_item("d.png"), make_item("e.png")],
            },
        )
        .unwrap();
    assert_quote_only_in_plan(&core, &set_batch.id);
    let set_done = wait_job_done(&core, &set_batch.id).await;
    assert_eq!(set_done.state, "accepted", "{set_done:?}");
    let set_result: MediaBatchResult = serde_json::from_value(set_done.result).unwrap();
    assert_eq!(set_result.message_ids.len(), 3);
    let group_id = set_result.media_group.as_ref().unwrap().id.clone();

    let (_, set0_xml) = profile_message_xml(&core, &set_result.message_ids[0]);
    let (_, set1_xml) = profile_message_xml(&core, &set_result.message_ids[1]);
    let (_, set2_xml) = profile_message_xml(&core, &set_result.message_ids[2]);
    let refer_pos = set0_xml
        .find("<extcommoninfo><refermsg><svrid>9000000000000000101</svrid><createtime>1765785600</createtime></refermsg><groupinfo>")
        .unwrap_or_else(|| panic!("expected combined extcommoninfo: {set0_xml}"));
    assert!(refer_pos > 0);
    let parsed_group0 = wechat_profile::MediaGroup::parse(&set0_xml).unwrap();
    assert_eq!(parsed_group0.id, group_id);
    assert_eq!(parsed_group0.count, 3);
    assert!(parsed_group0.media_expire_at.is_some());
    for later_xml in [&set1_xml, &set2_xml] {
        assert!(!later_xml.contains("<refermsg>"), "{later_xml}");
        let parsed = wechat_profile::MediaGroup::parse(later_xml).unwrap();
        assert_eq!(parsed.id, group_id);
        assert_eq!(parsed.count, 3);
    }

    let submissions = upstream.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 5);
    assert_eq!(
        (submissions[0].group, submissions[0].quote),
        (None, Some(expected_quote))
    );
    assert_eq!((submissions[1].group, submissions[1].quote), (None, None));
    assert!(submissions[2].group.is_some());
    assert_eq!(submissions[2].quote, Some(expected_quote));
    assert!(submissions[3].group.is_some());
    assert_eq!(submissions[3].quote, None);
    assert!(submissions[4].group.is_some());
    assert_eq!(submissions[4].quote, None);
}

/// A push session whose long link carries sticker pieces at the standard size.
/// The test thread answers each piece from the mailbox itself, so nothing else
/// on it is called.
struct MailboxPush;
impl crate::upstream::PushConnection for MailboxPush {
    fn heartbeat(
        &mut self,
        _: &mut wechat_protocol::AccountState,
        _: &[u8],
    ) -> anyhow::Result<wechat_protocol::wire::Heartbeat> {
        unreachable!()
    }
    fn sync(
        &mut self,
        _: &mut wechat_protocol::AccountState,
        _: &[u8],
        _: u32,
    ) -> anyhow::Result<wechat_protocol::wire::SyncBatch> {
        unreachable!()
    }
    fn poll(&mut self, _: Duration) -> anyhow::Result<Option<wechat_protocol::push::Notification>> {
        unreachable!()
    }
    fn sends_sticker_chunks(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn sticker_reply_carries_quote_on_every_longlink_chunk_and_in_projected_xml() {
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "sticker target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-sticker-target",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();

    // Seed one cached Saved sticker in the managed profile.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let identity = core.profile_identity("one").unwrap();
    let options = core.write_options("one", "seed-saved-sticker").unwrap();
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    wechat_profile::apply_saved_sticker_cache(
        &location,
        identity.uin,
        &identity.username,
        &sticker_id,
        GIF,
        &options,
    )
    .unwrap();
    wechat_profile::apply_saved_stickers(
        &location,
        &keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![sticker_id.clone()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: sticker_id.clone(),
                ..Default::default()
            }],
        },
        &options,
    )
    .unwrap();

    // Register a long-link mailbox so perform_sticker_send sends probe + continuation through it.
    let registration = core.open_long_link("one", &MailboxPush).unwrap();
    let mailbox = registration.mailbox.clone();
    type RecordedChunk = (bool, u32, Option<MediaQuote>);
    let recorded_chunks: Arc<Mutex<Vec<RecordedChunk>>> = Arc::new(Mutex::new(vec![]));
    let recorded_for_thread = recorded_chunks.clone();
    let gif_len = GIF.len() as u64;
    let sticker_id_for_thread = sticker_id.clone();
    let longlink_thread = std::thread::spawn(move || {
        let mut handled = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while handled < 2 && std::time::Instant::now() < deadline {
            mailbox
                .run(|chunk| {
                    handled += 1;
                    recorded_for_thread.lock().unwrap().push((
                        chunk.probe,
                        chunk.offset,
                        chunk.quote,
                    ));
                    let next_offset = if chunk.probe { 0 } else { gif_len };
                    let server_id = if chunk.probe {
                        0
                    } else {
                        9_000_000_000_000_000_555u64
                    };
                    let item = p::message(&[
                        p::int32(1, 0),
                        p::uint(2, next_offset),
                        p::uint(3, gif_len),
                        p::bytes(4, sticker_id_for_thread.as_bytes()),
                        p::uint(5, 1),
                        p::uint(6, server_id),
                    ])
                    .unwrap();
                    p::message(&[
                        p::bytes(1, &p::int32(1, 0)),
                        p::int32(2, 1),
                        p::bytes(3, &item),
                    ])
                })
                .unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let job = core
        .send_sticker(
            "one",
            "sticker-reply-1",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved {
                    sticker_id: sticker_id.clone(),
                },
                quote: Some(target),
            },
        )
        .unwrap();
    assert_quote_only_in_plan(&core, &job.id);
    let done = wait_job_done(&core, &job.id).await;
    longlink_thread.join().unwrap();
    drop(registration);

    assert_eq!(done.state, "available", "{done:?}");
    let chunks = recorded_chunks.lock().unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0], (true, 0, Some(expected_quote)));
    assert_eq!(chunks[1], (false, 0, Some(expected_quote)));

    let message_id = done.result["messageId"].as_str().unwrap();
    let (msg_type, xml) = profile_message_xml(&core, message_id);
    assert_eq!(msg_type, 47);
    assert!(
        xml.contains(
            "<gameext type=\"0\" content=\"0\"/><extcommoninfo><refermsg>\
                      <svrid>9000000000000000101</svrid><createtime>1765785600</createtime>\
                      </refermsg></extcommoninfo></msg>"
        ),
        "{xml}"
    );
}

#[tokio::test]
async fn media_reply_replays_after_original_recalled_and_detects_quote_conflicts() {
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "soon recalled",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-replay-target",
    );
    let _guard = core.lock_account("one").await.unwrap();

    // Queue photo, batch and sticker replies while original is still present.
    let img_a = core
        .upload_source("one", "a.png", "image/png", &png(32))
        .unwrap();
    let img_b = core
        .upload_source("one", "b.png", "image/png", &png(32))
        .unwrap();
    let photo_req = MediaSendRequest {
        thread_id: PEER.into(),
        kind: MediaKind::Image,
        source_id: img_a.id.clone(),
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote: Some(target.clone()),
    };
    let photo_job = core
        .send_media("one", "replay-photo", photo_req.clone())
        .unwrap();

    let batch_req = MediaBatchSendRequest {
        kind: MediaBatchSendKind::MediaBatch,
        thread_id: PEER.into(),
        as_set: Some(false),
        quote: Some(target.clone()),
        items: vec![
            MediaBatchItem {
                kind: MediaKind::Image,
                source_id: img_a.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                video_quality: None,
                image_quality: None,
            },
            MediaBatchItem {
                kind: MediaKind::Image,
                source_id: img_b.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                video_quality: None,
                image_quality: None,
            },
        ],
    };
    let batch_job = core
        .send_media_batch("one", "replay-batch", batch_req.clone())
        .unwrap();

    let (location, keys) = core.profile_location_keys("one").unwrap();
    let identity = core.profile_identity("one").unwrap();
    let options = core.write_options("one", "seed-replay-sticker").unwrap();
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    wechat_profile::apply_saved_sticker_cache(
        &location,
        identity.uin,
        &identity.username,
        &sticker_id,
        GIF,
        &options,
    )
    .unwrap();
    wechat_profile::apply_saved_stickers(
        &location,
        &keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![sticker_id.clone()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: sticker_id.clone(),
                ..Default::default()
            }],
        },
        &options,
    )
    .unwrap();
    let sticker_req = StickerSendRequest {
        kind: StickerSendKind::Sticker,
        thread_id: PEER.into(),
        source: StickerSendSource::Saved { sticker_id },
        quote: Some(target),
    };
    let sticker_job = core
        .send_sticker("one", "replay-sticker", sticker_req.clone())
        .unwrap();

    // Recall the quoted message, then verify identical replays still return the original jobs.
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    assert_eq!(
        core.send_media("one", "replay-photo", photo_req.clone())
            .unwrap()
            .id,
        photo_job.id
    );
    assert_eq!(
        core.send_media_batch("one", "replay-batch", batch_req.clone())
            .unwrap()
            .id,
        batch_job.id
    );
    assert_eq!(
        core.send_sticker("one", "replay-sticker", sticker_req.clone())
            .unwrap()
            .id,
        sticker_job.id
    );

    // Changing or dropping the quote on the same key is an idempotency conflict.
    let mut unquoted_photo = photo_req;
    unquoted_photo.quote = None;
    let err = core
        .send_media("one", "replay-photo", unquoted_photo)
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&err), "{err:#}");

    let mut unquoted_batch = batch_req;
    unquoted_batch.quote = None;
    let err = core
        .send_media_batch("one", "replay-batch", unquoted_batch)
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&err), "{err:#}");

    let mut unquoted_sticker = sticker_req;
    unquoted_sticker.quote = None;
    let err = core
        .send_sticker("one", "replay-sticker", unquoted_sticker)
        .unwrap_err();
    assert!(codes::IDEMPOTENCY_CONFLICT.is_in(&err), "{err:#}");
}

#[tokio::test]
async fn media_reply_refuses_unsupported_kinds_and_invalid_or_recalled_targets() {
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "valid target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-refusal-target",
    );
    let system_target = seed_message(
        &core,
        PEER,
        10000,
        "system notice",
        QUOTED_CREATE_TIME + 1,
        "9000000000000000102",
        "seed-system-target",
    );
    let other_thread_target = seed_message(
        &core,
        "other_peer",
        1,
        "other chat",
        QUOTED_CREATE_TIME + 2,
        "9000000000000000103",
        "seed-other-thread-target",
    );
    let recalled_target = seed_message(
        &core,
        PEER,
        1,
        "recalled target",
        QUOTED_CREATE_TIME + 3,
        "9000000000000000104",
        "seed-recalled-target",
    );
    recall_message(&core, PEER, "9000000000000000104");

    let file_src = core
        .upload_source("one", "note.txt", "text/plain", b"hello")
        .unwrap();
    let photo_src = core
        .upload_source("one", "photo.png", "image/png", &png(32))
        .unwrap();

    // File sends refuse quotes with UNSUPPORTED_QUOTE_SEND_KIND.
    let err = core
        .send_media(
            "one",
            "refuse-kind-file",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::File,
                source_id: file_src.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(target.clone()),
            },
        )
        .unwrap_err();
    assert!(codes::UNSUPPORTED_QUOTE_SEND_KIND.is_in(&err), "{err:#}");

    let send_photo_with = |key: &str, quote: QuoteSendReference| {
        core.send_media(
            "one",
            key,
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Image,
                source_id: photo_src.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(quote),
            },
        )
        .unwrap_err()
    };

    // Invalid reference syntax.
    let err = send_photo_with(
        "refuse-zero-svrid",
        QuoteSendReference {
            message_id: target.message_id.clone(),
            server_id: Some("0".into()),
        },
    );
    assert!(codes::INVALID_QUOTE_REFERENCE.is_in(&err), "{err:#}");

    // Mismatched server ID.
    let err = send_photo_with(
        "refuse-wrong-svrid",
        QuoteSendReference {
            message_id: target.message_id.clone(),
            server_id: Some("9999999999999999999".into()),
        },
    );
    assert!(codes::QUOTE_TARGET_MISMATCH.is_in(&err), "{err:#}");

    // Wrong thread.
    let err = send_photo_with("refuse-wrong-thread", other_thread_target);
    assert!(codes::QUOTE_TARGET_MISMATCH.is_in(&err), "{err:#}");

    // Missing saved message.
    let missing_id = crate::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_00000000000000000000000000000000".into(),
        local_id: "99999".into(),
    })
    .unwrap();
    let err = send_photo_with(
        "refuse-missing",
        QuoteSendReference {
            message_id: Some(missing_id),
            server_id: Some(QUOTED_SERVER_ID.into()),
        },
    );
    assert!(codes::QUOTE_TARGET_UNAVAILABLE.is_in(&err), "{err:#}");

    // Recalled target.
    let err = send_photo_with("refuse-recalled", recalled_target);
    assert!(codes::MESSAGE_RECALLED.is_in(&err), "{err:#}");

    // System message target.
    let err = send_photo_with("refuse-system", system_target);
    assert!(codes::UNSUPPORTED_QUOTE_TYPE.is_in(&err), "{err:#}");
}

#[tokio::test]
async fn batch_reply_preserves_item_zero_quote_across_recall_and_retry() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "batch recall target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-batch-recall-target",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();
    let img_a = core
        .upload_source("one", "a.png", "image/png", &png(32))
        .unwrap();
    let img_b = core
        .upload_source("one", "b.png", "image/png", &png(32))
        .unwrap();

    // Hold the account lock so item 0 is not created yet when the original is recalled,
    // and force item 0's first transport route lookup to fail retryably before upload.
    let guard = core.lock_account("one").await.unwrap();
    let batch_job = core
        .send_media_batch(
            "one",
            "batch-recall-retry",
            MediaBatchSendRequest {
                kind: MediaBatchSendKind::MediaBatch,
                thread_id: PEER.into(),
                as_set: Some(false),
                quote: Some(target),
                items: vec![
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: img_a.id,
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                    MediaBatchItem {
                        kind: MediaKind::Image,
                        source_id: img_b.id,
                        standard_source_id: None,
                        thumbnail_source_id: None,
                        play_seconds: None,
                        video_quality: None,
                        image_quality: None,
                    },
                ],
            },
        )
        .unwrap();
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    upstream.fail_next_route.store(true, Ordering::SeqCst);
    drop(guard);

    let failed = wait_job_done(&core, &batch_job.id).await;
    assert_eq!(failed.state, "partial", "{failed:?}");
    assert!(failed.retryable, "{failed:?}");
    let first_outcome: MediaBatchResult = serde_json::from_value(failed.result.clone()).unwrap();
    assert_eq!(first_outcome.items[0].state, MediaBatchItemState::Failed);
    assert_eq!(first_outcome.items[1].state, MediaBatchItemState::Accepted);

    // Retry while the original message is still recalled; item 0 must keep its sealed quote
    // and item 1 must not be resent.
    core.retry_media_job("one", &batch_job.id).unwrap();
    let done = wait_job_done(&core, &batch_job.id).await;
    assert_eq!(done.state, "accepted", "{done:?}");
    let outcome: MediaBatchResult = serde_json::from_value(done.result.clone()).unwrap();
    assert_eq!(outcome.items[0].state, MediaBatchItemState::Accepted);
    assert_eq!(outcome.items[1].state, MediaBatchItemState::Accepted);

    let (_, xml0) = profile_message_xml(&core, outcome.items[0].message_id.as_deref().unwrap());
    let (_, xml1) = profile_message_xml(&core, outcome.items[1].message_id.as_deref().unwrap());
    assert!(
        xml0.contains(
            "<extcommoninfo><refermsg><svrid>9000000000000000101</svrid>\
             <createtime>1765785600</createtime></refermsg></extcommoninfo></msg>"
        ),
        "{xml0}"
    );
    assert!(!xml1.contains("<refermsg>"), "{xml1}");

    let submissions = upstream.submissions.lock().unwrap();
    // Item 1 succeeded on the first pass (unquoted), then item 0 succeeded on retry (quoted).
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0].quote, None);
    assert_eq!(submissions[1].quote, Some(expected_quote));
}

#[tokio::test]
async fn uncached_saved_sticker_reply_downloads_stages_quote_and_projects_xml() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        1,
        "uncached sticker target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-uncached-sticker-target",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();

    // Seed Saved sticker metadata with a CDN URL and no local Persist cache file.
    *upstream.public_http_body.lock().unwrap() = Some(GIF.to_vec());
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "seed-uncached-saved").unwrap();
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    wechat_profile::apply_saved_stickers(
        &location,
        &keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![sticker_id.clone()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: sticker_id.clone(),
                cdn_url: "https://vweixinf.tc.qq.com/sticker.gif".into(),
                ..Default::default()
            }],
        },
        &options,
    )
    .unwrap();

    let registration = core.open_long_link("one", &MailboxPush).unwrap();
    let mailbox = registration.mailbox.clone();
    let recorded: Arc<Mutex<Vec<Option<MediaQuote>>>> = Arc::new(Mutex::new(vec![]));
    let recorded_for_thread = recorded.clone();
    let gif_len = GIF.len() as u64;
    let sticker_id_for_thread = sticker_id.clone();
    let longlink_thread = std::thread::spawn(move || {
        let mut handled = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while handled < 2 && std::time::Instant::now() < deadline {
            mailbox
                .run(|chunk| {
                    handled += 1;
                    recorded_for_thread.lock().unwrap().push(chunk.quote);
                    let next_offset = if chunk.probe { 0 } else { gif_len };
                    let server_id = if chunk.probe {
                        0
                    } else {
                        9_000_000_000_000_000_777u64
                    };
                    let item = p::message(&[
                        p::int32(1, 0),
                        p::uint(2, next_offset),
                        p::uint(3, gif_len),
                        p::bytes(4, sticker_id_for_thread.as_bytes()),
                        p::uint(5, 1),
                        p::uint(6, server_id),
                    ])
                    .unwrap();
                    p::message(&[
                        p::bytes(1, &p::int32(1, 0)),
                        p::int32(2, 1),
                        p::bytes(3, &item),
                    ])
                })
                .unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    });

    let job = core
        .send_sticker(
            "one",
            "uncached-sticker-reply",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved { sticker_id },
                quote: Some(target),
            },
        )
        .unwrap();
    assert_quote_only_in_plan(&core, &job.id);
    let done = wait_job_done(&core, &job.id).await;
    longlink_thread.join().unwrap();
    drop(registration);

    assert_eq!(done.state, "available", "{done:?}");
    assert_eq!(upstream.public_http_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![Some(expected_quote), Some(expected_quote)]
    );
    let (_, xml) = profile_message_xml(&core, done.result["messageId"].as_str().unwrap());
    assert!(
        xml.contains(
            "<extcommoninfo><refermsg><svrid>9000000000000000101</svrid>\
             <createtime>1765785600</createtime></refermsg></extcommoninfo></msg>"
        ),
        "{xml}"
    );
}

#[tokio::test]
async fn sticker_reply_without_long_link_falls_back_to_short_link() {
    let calls = Arc::new(AtomicUsize::new(0));
    let short_upstream = Arc::new(ShortLinkFallbackUpstream {
        calls: calls.clone(),
    });
    let (_short_dir, short_core) = managed_reply_core_with(Arc::new(short_upstream));
    let short_target = seed_message(
        &short_core,
        PEER,
        1,
        "short-link target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-short-link-target",
    );
    let sticker_id = format!("{:x}", Md5::digest(GIF));
    let (short_loc, short_keys) = short_core.profile_location_keys("one").unwrap();
    let short_identity = short_core.profile_identity("one").unwrap();
    let short_opts = short_core
        .write_options("one", "seed-short-link-sticker")
        .unwrap();
    wechat_profile::apply_saved_sticker_cache(
        &short_loc,
        short_identity.uin,
        &short_identity.username,
        &sticker_id,
        GIF,
        &short_opts,
    )
    .unwrap();
    wechat_profile::apply_saved_stickers(
        &short_loc,
        &short_keys,
        &wechat_profile::SavedStickerProjection {
            order: vec![sticker_id.clone()],
            removed_metadata: vec![],
            records: vec![wechat_profile::SavedStickerRecord {
                id: sticker_id.clone(),
                ..Default::default()
            }],
        },
        &short_opts,
    )
    .unwrap();
    let short_job = short_core
        .send_sticker(
            "one",
            "short-link-fallback-sticker",
            StickerSendRequest {
                kind: StickerSendKind::Sticker,
                thread_id: PEER.into(),
                source: StickerSendSource::Saved { sticker_id },
                quote: Some(short_target),
            },
        )
        .unwrap();
    let short_done = wait_job_done(&short_core, &short_job.id).await;
    assert_eq!(short_done.state, "needs_review", "{short_done:?}");
    assert!(
        calls.load(Ordering::SeqCst) >= 1,
        "expected short-link transport fallback when no long-link mailbox is registered"
    );
}

#[tokio::test]
async fn media_reply_refuses_announcement_and_invalid_create_time() {
    let (_dir, core, _upstream) = managed_reply_core();
    let announcement = seed_message_with_source(
        &core,
        PEER,
        1,
        "@All group notice",
        "<msgsource><atuserlist>announcement@all</atuserlist></msgsource>",
        QUOTED_CREATE_TIME,
        "9000000000000000105",
        "seed-announcement-target",
    );
    let zero_time = seed_message(
        &core,
        PEER,
        1,
        "zero create time",
        0,
        "9000000000000000106",
        "seed-zero-time-target",
    );
    let overflow_time = seed_message(
        &core,
        PEER,
        1,
        "overflow create time",
        i32::MAX as u64 + 1,
        "9000000000000000107",
        "seed-overflow-time-target",
    );
    let photo_src = core
        .upload_source("one", "photo.png", "image/png", &png(32))
        .unwrap();
    let send_with = |key: &str, quote: QuoteSendReference| {
        core.send_media(
            "one",
            key,
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Image,
                source_id: photo_src.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(quote),
            },
        )
        .unwrap_err()
    };

    let err = send_with("refuse-announcement", announcement);
    assert!(codes::UNSUPPORTED_QUOTE_TYPE.is_in(&err), "{err:#}");

    let err = send_with("refuse-zero-time", zero_time);
    assert!(codes::QUOTE_CONTENT_UNAVAILABLE.is_in(&err), "{err:#}");

    let err = send_with("refuse-overflow-time", overflow_time);
    assert!(codes::QUOTE_CONTENT_UNAVAILABLE.is_in(&err), "{err:#}");
}

#[path = "quote_reference_tests.rs"]
mod quote_reference_tests;
#[path = "media_voice_reply_tests.rs"]
mod voice_reply_tests;
