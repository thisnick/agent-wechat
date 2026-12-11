use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use wechat_media::channels::{
    apply_channels_prefix, channels_prefix_keystream, CHANNELS_PREFIX_BYTES,
};
use wechat_profile::{MomentObject, MomentTimeline};
use wechat_protocol::transport::{
    AsyncHttpBodySink, HttpRequest, HttpResponse, HttpResponseHead, HttpTransport, TransportFuture,
};
use wechat_protocol::{AccountState, ChannelsMedia, ChannelsPost};
use wechat_store::Store;

const BIG: u64 = 1 << 63;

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

/// Minimal ISO/IEC 14496-12 MP4 header (`ftyp` + `moov` + large `mdat` header)
/// so offset-0 streaming container validation accepts a 700 MiB virtual video.
fn huge_mp4_head(total_size: u64, head_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(head_len);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x10, b'm', b'o', b'o', b'v', 0x00, 0x00, 0x00, 0x08, b'm', b'v', b'h',
        b'd',
    ]);
    let mdat_size = total_size - 40;
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&mdat_size.to_be_bytes());
    while out.len() < head_len {
        out.push(((out.len() * 17 + 3) % 251) as u8);
    }
    out
}

struct MockChannelsCdn {
    total_size: u64,
    encrypted_head: Vec<u8>,
    tail_pattern: Vec<u8>,
    fail_token: Mutex<Option<(String, u16)>>,
    force_status: Mutex<Option<u16>>,
    requests: Mutex<Vec<(String, Option<String>)>>,
}

impl HttpTransport for MockChannelsCdn {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        unreachable!("streaming uses send_streaming_async")
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let range = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                .map(|(_, v)| v.clone());
            self.requests
                .lock()
                .unwrap()
                .push((req.url.as_str().to_owned(), range.clone()));

            let forced = *self.force_status.lock().unwrap();
            if let Some(status) = forced {
                let head = HttpResponseHead {
                    status,
                    headers: vec![],
                };
                sink.head(&head).await?;
                return Ok(head);
            }
            let fail_token = self.fail_token.lock().unwrap().clone();
            if let Some((bad_token, status)) = fail_token {
                if req.url.as_str().contains(&bad_token) {
                    let head = HttpResponseHead {
                        status,
                        headers: vec![],
                    };
                    sink.head(&head).await?;
                    return Ok(head);
                }
            }
            let (start, end) = match range.as_deref() {
                Some(spec) => {
                    let (s, e) = spec
                        .strip_prefix("bytes=")
                        .unwrap()
                        .split_once('-')
                        .unwrap();
                    let s: u64 = s.parse().unwrap();
                    let e = if e.is_empty() {
                        self.total_size - 1
                    } else {
                        e.parse::<u64>().unwrap().min(self.total_size - 1)
                    };
                    (s, e)
                }
                None => (0, self.encrypted_head.len() as u64 - 1),
            };
            let len = (end - start + 1) as usize;
            let body = if start == 0 && (end as usize) < self.encrypted_head.len() {
                self.encrypted_head[start as usize..=end as usize].to_vec()
            } else {
                self.tail_pattern[..len].to_vec()
            };
            let head = HttpResponseHead {
                status: 206,
                headers: vec![
                    ("Content-Type".into(), "video/mp4".into()),
                    ("X-ErrNo".into(), "0".into()),
                    ("Content-Length".into(), body.len().to_string()),
                    (
                        "Content-Range".into(),
                        format!("bytes {start}-{end}/{}", self.total_size),
                    ),
                ],
            };
            sink.head(&head).await?;
            for piece in body.chunks(8192) {
                sink.chunk(piece).await?;
            }
            Ok(head)
        })
    }
}

struct ChannelsStreamUpstream {
    http: Arc<MockChannelsCdn>,
    resolve_count: AtomicUsize,
    advertised_size: Option<u64>,
    decode_key: u64,
}

impl crate::upstream::Upstream for ChannelsStreamUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        checkpoint()?;
        let n = self.resolve_count.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=huge",
            &format!("&token=tok{n}"),
            self.decode_key,
            self.advertised_size,
        ))
    }
}

fn setup_channels_post(core: &Core, tid: u64) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "moments-stream-fixture").unwrap();
    let xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject>",
        "<contentStyle>28</contentStyle><finderFeed>",
        "<objectId>15072954910392160858</objectId>",
        "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Long Clip</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>http://finder.invalid/cover.png</coverUrl>",
        "<videoPlayDuration>734</videoPlayDuration>",
        "</media></mediaList></finderFeed></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &MomentObject {
            id: tid,
            nickname: "Friend".into(),
            create_time: 1_790_000_000,
            object_desc: xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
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
}

async fn drain_stream(mut body: MomentStreamBody) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = body.rx.recv().await {
        out.extend_from_slice(&chunk.unwrap());
    }
    out
}

const HUGE_TOTAL: u64 = 700 * 1024 * 1024;
const DECODE_KEY: u64 = 777;

struct StreamFixture {
    _tmp: tempfile::TempDir,
    core: Arc<Core>,
    cdn: Arc<MockChannelsCdn>,
    upstream: Arc<ChannelsStreamUpstream>,
    plain_head: Vec<u8>,
    tail_pattern: Vec<u8>,
    tid_str: String,
}

fn build_stream_fixture(tid: u64) -> StreamFixture {
    let plain_head = huge_mp4_head(HUGE_TOTAL, CHANNELS_PREFIX_BYTES);
    let mut encrypted_head = plain_head.clone();
    apply_channels_prefix(
        &mut encrypted_head,
        0,
        &channels_prefix_keystream(DECODE_KEY),
    );
    let tail_pattern: Vec<u8> = (0..16_384).map(|i| ((i * 29 + 11) % 251) as u8).collect();

    let cdn = Arc::new(MockChannelsCdn {
        total_size: HUGE_TOTAL,
        encrypted_head,
        tail_pattern: tail_pattern.clone(),
        fail_token: Mutex::new(None),
        force_status: Mutex::new(None),
        requests: Mutex::new(Vec::new()),
    });
    let upstream = Arc::new(ChannelsStreamUpstream {
        http: cdn.clone(),
        resolve_count: AtomicUsize::new(0),
        advertised_size: Some(HUGE_TOTAL),
        decode_key: DECODE_KEY,
    });

    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    setup_channels_post(&core, tid);
    StreamFixture {
        _tmp: tmp,
        core,
        cdn,
        upstream,
        plain_head,
        tail_pattern,
        tid_str: tid.to_string(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_video_above_512_mib_streams_ranges_and_caches_resolution() {
    let fx = build_stream_fixture(BIG + 901);

    // 1. Offset-0 Range request resolves once, decodes prefix, advertises 700 MiB total.
    let first = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=0-65535".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let MomentMediaStream::Stream(body) = first else {
        panic!("expected Stream");
    };
    assert_eq!(body.content_type, "video/mp4");
    assert_eq!(body.byte_length, Some(HUGE_TOTAL));
    assert_eq!(body.range, Some((0, 65_535)));
    let etag = body.etag.clone();
    assert_eq!(drain_stream(body).await, &fx.plain_head[..65_536]);
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 1);

    // 2. Tiny `bytes=0-1` probe hits cache, validates container, and returns exact 2 bytes.
    let probe = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=0-1".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let MomentMediaStream::Stream(probe_body) = probe else {
        panic!("expected Stream");
    };
    assert_eq!(probe_body.range, Some((0, 1)));
    assert_eq!(drain_stream(probe_body).await, &fx.plain_head[..2]);
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 1);

    // 3. Seek past 512 MiB hits cache and streams raw MP4 bytes without XOR.
    let seek_start = 600 * 1024 * 1024u64;
    let seek_end = seek_start + 4095;
    let seek = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some(format!("bytes={seek_start}-{seek_end}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let MomentMediaStream::Stream(seek_body) = seek else {
        panic!("expected Stream");
    };
    assert_eq!(seek_body.range, Some((seek_start, seek_end)));
    assert_eq!(drain_stream(seek_body).await, &fx.tail_pattern[..4096]);
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 1);

    // 4. Conditional If-None-Match -> 304, out-of-bounds -> 416.
    let not_mod = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                if_none_match: Some(etag),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(not_mod, MomentMediaStream::NotModified { .. }));

    let unsatisfiable = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some(format!("bytes={HUGE_TOTAL}-")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        unsatisfiable,
        MomentMediaStream::RangeNotSatisfiable {
            total_bytes: HUGE_TOTAL,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_video_stream_retries_stale_cache_clears_on_logout_and_maps_404() {
    let fx = build_stream_fixture(BIG + 902);
    let seek_start = 600 * 1024 * 1024u64;
    let seek_end = seek_start + 4095;

    // Populate cache with tok1.
    let initial = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some(format!("bytes={seek_start}-{seek_end}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(initial, MomentMediaStream::Stream(_)));
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 1);

    // Expired cached token (403 on tok1) evicts cache and re-resolves ONCE to tok2.
    *fx.cdn.fail_token.lock().unwrap() = Some(("token=tok1".into(), 403));
    let retried = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some(format!("bytes={seek_start}-{seek_end}")),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let MomentMediaStream::Stream(retried_body) = retried else {
        panic!("expected Stream after cache eviction retry");
    };
    assert_eq!(drain_stream(retried_body).await, &fx.tail_pattern[..4096]);
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 2);
    *fx.cdn.fail_token.lock().unwrap() = None;

    // Logout/cache clear evicts cached source, forcing a fresh resolution.
    fx.core.clear_ephemeral_account_caches("one");
    let after_clear = fx
        .core
        .moment_media_stream(
            "one",
            &fx.tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                head_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(after_clear, MomentMediaStream::Stream(_)));
    assert_eq!(fx.upstream.resolve_count.load(Ordering::Acquire), 3);

    // Persistent upstream 404/410 maps to MOMENT_MEDIA_UNAVAILABLE (404), never TOO_LARGE.
    for status in [404u16, 410] {
        fx.core.clear_ephemeral_account_caches("one");
        *fx.cdn.force_status.lock().unwrap() = Some(status);
        let err = fx
            .core
            .moment_media_stream(
                "one",
                &fx.tid_str,
                0,
                false,
                MomentMediaRangeRequest {
                    range: Some("bytes=0-1023".into()),
                    ..Default::default()
                },
            )
            .await
            .err()
            .unwrap();
        assert!(codes::MOMENT_MEDIA_UNAVAILABLE.is(&err), "{err:#}");
        assert!(!codes::MOMENTS_MEDIA_TOO_LARGE.is_in(&err), "{err:#}");
    }
}

/// Realistic Channels CDN fixture that reproduces all three observed CDN quirks:
/// 1. MMTLS metadata advertises a larger upload `file_size` than the served object;
/// 2. Full-file `Range` requests (`bytes=0-` or `bytes=0-<total-1>`) answer `200 OK`;
/// 3. Non-zero range starts inside `< 128 KiB` corrupt bytes `< 128 KiB`.
struct RealisticChannelsCdn {
    encrypted: Vec<u8>,
    always_200: bool,
    octet_stream_after_prefix: bool,
    requests: Mutex<Vec<Option<String>>>,
}

impl HttpTransport for RealisticChannelsCdn {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        unreachable!("streaming uses send_streaming_async")
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let range = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                .map(|(_, v)| v.clone());
            self.requests.lock().unwrap().push(range.clone());
            let total = self.encrypted.len();
            let (start, end, ranged) = match range.as_deref() {
                Some(spec) => {
                    let (s, e) = spec
                        .strip_prefix("bytes=")
                        .unwrap()
                        .split_once('-')
                        .unwrap();
                    let s: usize = s.parse().unwrap();
                    let e = if e.is_empty() {
                        total - 1
                    } else {
                        e.parse::<usize>().unwrap().min(total - 1)
                    };
                    (s, e, true)
                }
                None => (0, total - 1, false),
            };
            let full_file = start == 0 && end + 1 == total;
            let status = if !ranged || self.always_200 || full_file {
                200
            } else {
                206
            };
            let (slice_start, slice_end) = if status == 200 {
                (0, total - 1)
            } else {
                (start, end)
            };
            let mut body = self.encrypted[slice_start..=slice_end].to_vec();
            if status == 206 && slice_start > 0 && slice_start < CHANNELS_PREFIX_BYTES {
                let corrupt_end = CHANNELS_PREFIX_BYTES
                    .saturating_sub(slice_start)
                    .min(body.len());
                for byte in &mut body[..corrupt_end] {
                    *byte ^= 0xFF;
                }
            }
            let content_type =
                if self.octet_stream_after_prefix && slice_start >= CHANNELS_PREFIX_BYTES {
                    "application/octet-stream"
                } else {
                    "video/mp4"
                };
            let mut headers = vec![
                ("Content-Type".into(), content_type.into()),
                ("X-ErrNo".into(), "0".into()),
                ("Content-Length".into(), body.len().to_string()),
            ];
            if status == 206 {
                headers.push((
                    "Content-Range".into(),
                    format!("bytes {slice_start}-{slice_end}/{total}"),
                ));
            }
            let head = HttpResponseHead { status, headers };
            sink.head(&head).await?;
            for piece in body.chunks(16_384) {
                sink.chunk(piece).await?;
            }
            Ok(head)
        })
    }
}

struct RealisticChannelsUpstream {
    http: Arc<RealisticChannelsCdn>,
    resolve_count: AtomicUsize,
    advertised_size: Option<u64>,
    decode_key: u64,
}

impl crate::upstream::Upstream for RealisticChannelsUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        checkpoint()?;
        self.resolve_count.fetch_add(1, Ordering::AcqRel);
        Ok(ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=real",
            "&token=t1",
            self.decode_key,
            self.advertised_size,
        ))
    }
}

fn setup_realistic_core(
    plain_len: usize,
    advertised_size: Option<u64>,
    always_200: bool,
    tid: u64,
    fav_id: u32,
) -> (
    tempfile::TempDir,
    Arc<Core>,
    Arc<RealisticChannelsCdn>,
    Arc<RealisticChannelsUpstream>,
    Vec<u8>,
) {
    let plain = huge_mp4_head(plain_len as u64, plain_len);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(DECODE_KEY));
    let cdn = Arc::new(RealisticChannelsCdn {
        encrypted,
        always_200,
        octet_stream_after_prefix: true,
        requests: Mutex::new(Vec::new()),
    });
    let upstream = Arc::new(RealisticChannelsUpstream {
        http: cdn.clone(),
        resolve_count: AtomicUsize::new(0),
        advertised_size,
        decode_key: DECODE_KEY,
    });
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "channels-realistic-fx").unwrap();
    let moment_xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject>",
        "<contentStyle>28</contentStyle><finderFeed>",
        "<objectId>9000000000000000001</objectId>",
        "<objectNonceId>1111111111_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Clip</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<videoPlayDuration>111</videoPlayDuration>",
        "</media></mediaList></finderFeed></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &MomentObject {
            id: tid,
            nickname: "Friend".into(),
            create_time: 1_790_000_001,
            object_desc: moment_xml.as_bytes().to_vec(),
            ..Default::default()
        },
        true,
    )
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
    let fav_xml = concat!(
        "<favitem type=\"20\"><title>Studio</title><finderFeed>",
        "<objectId>9000000000000000002</objectId>",
        "<objectNonceId>2222222222_0_38_12_4</objectNonceId>",
        "<feedType>4</feedType><nickname>Studio</nickname><desc>Saved Clip</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<videoPlayDuration>111</videoPlayDuration>",
        "</media></mediaList></finderFeed></favitem>",
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteItemChange {
            id: fav_id,
            item_type: 20,
            flag: 0,
            update_time: 1_790_000_002,
            update_seq: fav_id,
        }],
        &[fav_id as u8],
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: fav_id,
            flag: 0,
            update_time: 1_790_000_002,
            update_seq: fav_id,
            edit_count: 1,
            xml: fav_xml.into(),
        }],
        &options,
    )
    .unwrap();
    (tmp, core, cdn, upstream, plain)
}

async fn open_channels_target(
    core: &Arc<Core>,
    tid: Option<&str>,
    fav_id: Option<u32>,
    req: MomentMediaRangeRequest,
) -> MomentStreamBody {
    let stream = match (tid, fav_id) {
        (Some(tid), None) => core
            .moment_media_stream("one", tid, 0, false, req)
            .await
            .unwrap(),
        (None, Some(fav)) => core
            .favorite_channels_media_stream("one", fav, false, req)
            .await
            .unwrap(),
        _ => unreachable!(),
    };
    let MomentMediaStream::Stream(body) = stream else {
        panic!("expected Stream");
    };
    body
}

async fn assert_channels_range_matrix(
    core: &Arc<Core>,
    cdn: &RealisticChannelsCdn,
    plain: &[u8],
    tid: Option<&str>,
    fav_id: Option<u32>,
) {
    let total = plain.len() as u64;
    // 1. Cold HEAD must report actual CDN length (not mismatched metadata) and stable ETag.
    let head = open_channels_target(
        core,
        tid,
        fav_id,
        MomentMediaRangeRequest {
            head_only: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(head.byte_length, Some(total));
    assert_eq!(head.range, None);
    assert_eq!(head.content_type, "video/mp4");
    let etag = head.etag.clone();
    assert!(drain_stream(head).await.is_empty());

    // 2. Prefix probes (0-1, 8-27, 32-39) serve exact decrypted bytes from cache (0 CDN calls).
    let reqs_before = cdn.requests.lock().unwrap().len();
    for (spec, start, end) in [
        ("bytes=0-1", 0u64, 1u64),
        ("bytes=8-27", 8, 27),
        ("bytes=32-39", 32, 39),
    ] {
        let body = open_channels_target(
            core,
            tid,
            fav_id,
            MomentMediaRangeRequest {
                range: Some(spec.into()),
                if_range: Some(etag.clone()),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(body.byte_length, Some(total));
        assert_eq!(body.range, Some((start, end)));
        assert_eq!(body.etag, etag);
        assert_eq!(body.content_type, "video/mp4");
        assert_eq!(
            drain_stream(body).await,
            plain[start as usize..=end as usize]
        );
    }
    assert_eq!(cdn.requests.lock().unwrap().len(), reqs_before);

    // 3. Full-file open-ended range, < 4 MiB capped range, boundary-spanning, mid, tail, suffix.
    for (spec, start, end) in [
        ("bytes=0-", 0u64, total - 1),
        ("bytes=0-4194303", 0, total - 1),
        ("bytes=131000-131200", 131_000, 131_200),
        ("bytes=150000-150099", 150_000, 150_099),
        ("bytes=260000-", 260_000, total - 1),
        ("bytes=-500", total - 500, total - 1),
    ] {
        let body = open_channels_target(
            core,
            tid,
            fav_id,
            MomentMediaRangeRequest {
                range: Some(spec.into()),
                if_range: Some(etag.clone()),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(body.byte_length, Some(total), "{spec}");
        assert_eq!(body.range, Some((start, end)), "{spec}");
        assert_eq!(body.etag, etag, "{spec}");
        assert_eq!(body.content_type, "video/mp4", "{spec}");
        assert_eq!(
            drain_stream(body).await,
            plain[start as usize..=end as usize],
            "{spec}"
        );
    }

    // 4. Un-ranged GET and mismatched If-Range return 200 OK with the same ETag and total.
    for req in [
        MomentMediaRangeRequest::default(),
        MomentMediaRangeRequest {
            range: Some("bytes=0-1".into()),
            if_range: Some("\"stale-etag\"".into()),
            ..Default::default()
        },
    ] {
        let full = open_channels_target(core, tid, fav_id, req).await;
        assert_eq!(full.byte_length, Some(total));
        assert_eq!(full.range, None);
        assert_eq!(full.etag, etag);
        assert_eq!(drain_stream(full).await, plain);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_moments_and_favorites_stay_consistent_across_head_full_ranges_and_prefix_reads() {
    let tid = BIG + 910;
    let (_tmp, core, cdn, _upstream, plain) =
        setup_realistic_core(262_144, Some(122 * 1024 * 1024), false, tid, 91);
    let tid_str = tid.to_string();
    assert_channels_range_matrix(&core, &cdn, &plain, Some(&tid_str), None).await;
    assert_channels_range_matrix(&core, &cdn, &plain, None, Some(91)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_stream_slices_always_200_cdn_and_serves_small_video_from_prefix() {
    // 1. Upstream that ignores Range on every request (always returns 200 OK).
    let tid = BIG + 911;
    let (_tmp, core, cdn, _upstream, plain) =
        setup_realistic_core(262_144, Some(99 * 1024 * 1024), true, tid, 92);
    let tid_str = tid.to_string();
    assert_channels_range_matrix(&core, &cdn, &plain, Some(&tid_str), None).await;

    // 2. Small video <= 128 KiB is served completely from cached prefix after the single probe.
    let small_tid = BIG + 912;
    let (_tmp2, core2, cdn2, _upstream2, small_plain) =
        setup_realistic_core(65_536, Some(99 * 1024 * 1024), false, small_tid, 93);
    let small_str = small_tid.to_string();
    let total = small_plain.len() as u64;
    let head = open_channels_target(
        &core2,
        Some(&small_str),
        None,
        MomentMediaRangeRequest {
            head_only: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(head.byte_length, Some(total));
    let etag = head.etag.clone();
    assert_eq!(cdn2.requests.lock().unwrap().len(), 1);

    for (spec, expected_range, expected_slice) in [
        (None, None, &small_plain[..]),
        (Some("bytes=0-"), Some((0, total - 1)), &small_plain[..]),
        (Some("bytes=8-27"), Some((8, 27)), &small_plain[8..=27]),
        (
            Some("bytes=-16"),
            Some((total - 16, total - 1)),
            &small_plain[small_plain.len() - 16..],
        ),
    ] {
        let body = open_channels_target(
            &core2,
            Some(&small_str),
            None,
            MomentMediaRangeRequest {
                range: spec.map(str::to_owned),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(body.byte_length, Some(total));
        assert_eq!(body.range, expected_range);
        assert_eq!(body.etag, etag);
        assert_eq!(drain_stream(body).await, expected_slice);
    }
    assert_eq!(cdn2.requests.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_200_fallback_past_skip_cap_fails_without_retrying_or_evicting_cache() {
    let tid = BIG + 914;
    let total = 5 * 1024 * 1024;
    let (_tmp, core, cdn, upstream, plain) =
        setup_realistic_core(total, Some(total as u64), true, tid, 94);
    let tid_str = tid.to_string();

    // Populate the cache with a cold HEAD (1 MMTLS resolve + 1 prefix probe).
    let head = open_channels_target(
        &core,
        Some(&tid_str),
        None,
        MomentMediaRangeRequest {
            head_only: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(head.byte_length, Some(total as u64));
    assert_eq!(upstream.resolve_count.load(Ordering::Acquire), 1);
    assert_eq!(cdn.requests.lock().unwrap().len(), 1);

    // Seeking past the 4 MiB 200-OK skip cap on an always-200 CDN fails immediately
    // without evicting the cached source or re-resolving MMTLS.
    let err = core
        .moment_media_stream(
            "one",
            &tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=5000000-5000099".into()),
                ..Default::default()
            },
        )
        .await
        .err()
        .unwrap();
    assert!(codes::MOMENTS_MEDIA_DOWNLOAD_FAILED.is(&err), "{err:#}");
    assert_eq!(upstream.resolve_count.load(Ordering::Acquire), 1);
    assert_eq!(cdn.requests.lock().unwrap().len(), 2);

    // Cached prefix stays intact: a subsequent prefix read uses 0 additional CDN calls.
    let probe = open_channels_target(
        &core,
        Some(&tid_str),
        None,
        MomentMediaRangeRequest {
            range: Some("bytes=0-1".into()),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(drain_stream(probe).await, &plain[..2]);
    assert_eq!(upstream.resolve_count.load(Ordering::Acquire), 1);
    assert_eq!(cdn.requests.lock().unwrap().len(), 2);
}

/// Probe requests (`bytes=0-131071`) return `206` with unknown total (`/*`).
/// Subsequent requests ignore `Range` and return `200 OK` with `Content-Length`.
struct UnknownTotalThen200Cdn {
    encrypted: Vec<u8>,
}

impl HttpTransport for UnknownTotalThen200Cdn {
    fn send<'a>(&'a self, _: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        unreachable!("streaming uses send_streaming_async")
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let probe_spec = format!("bytes=0-{}", CHANNELS_PREFIX_BYTES - 1);
            let is_probe = req
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("range") && v == &probe_spec);
            if is_probe {
                let slice = &self.encrypted[..CHANNELS_PREFIX_BYTES];
                let head = HttpResponseHead {
                    status: 206,
                    headers: vec![
                        ("Content-Type".into(), "video/mp4".into()),
                        ("X-ErrNo".into(), "0".into()),
                        ("Content-Length".into(), slice.len().to_string()),
                        (
                            "Content-Range".into(),
                            format!("bytes 0-{}/*", CHANNELS_PREFIX_BYTES - 1),
                        ),
                    ],
                };
                sink.head(&head).await?;
                sink.chunk(slice).await?;
                return Ok(head);
            }
            let head = HttpResponseHead {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "video/mp4".into()),
                    ("X-ErrNo".into(), "0".into()),
                    ("Content-Length".into(), self.encrypted.len().to_string()),
                ],
            };
            sink.head(&head).await?;
            for piece in self.encrypted.chunks(16_384) {
                sink.chunk(piece).await?;
            }
            Ok(head)
        })
    }
}

struct UnknownTotalUpstream {
    http: Arc<UnknownTotalThen200Cdn>,
}

impl crate::upstream::Upstream for UnknownTotalUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_channels_media(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        checkpoint()?;
        Ok(ChannelsMedia::for_tests(
            "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=unk",
            "&token=t1",
            DECODE_KEY,
            None,
        ))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_unknown_total_probe_clamps_capped_200_fallback_and_avoids_u64_max_overflow() {
    let plain = huge_mp4_head(262_144, 262_144);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(DECODE_KEY));

    let cdn = Arc::new(UnknownTotalThen200Cdn { encrypted });
    let upstream = Arc::new(UnknownTotalUpstream { http: cdn });
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream).unwrap();
    core.test_managed_profile("one", &login_state()).unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();
    let tid = BIG + 913;
    setup_channels_post(&core, tid);
    let tid_str = tid.to_string();

    // 1. Cold HEAD gets unknown total (200 without Content-Length), caching the 128 KiB prefix.
    let head = open_channels_target(
        &core,
        Some(&tid_str),
        None,
        MomentMediaRangeRequest {
            head_only: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(head.byte_length, None);

    // 2. Desktop-capped Range: bytes=0-4194303 against a 256 KiB 200 OK fallback clamps to 0..262143.
    let capped = open_channels_target(
        &core,
        Some(&tid_str),
        None,
        MomentMediaRangeRequest {
            range: Some("bytes=0-4194303".into()),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(capped.byte_length, Some(262_144));
    assert_eq!(capped.range, Some((0, 262_143)));
    assert_eq!(drain_stream(capped).await, plain);

    // 3. Re-probe with unknown total and send open-ended bytes=0- and bytes=8- against 200 OK:
    // both prepend the cached prefix and return 206 Partial Content with exact bytes.
    for (spec, start) in [("bytes=0-", 0u64), ("bytes=8-", 8u64)] {
        core.clear_ephemeral_account_caches("one");
        let open_end = open_channels_target(
            &core,
            Some(&tid_str),
            None,
            MomentMediaRangeRequest {
                range: Some(spec.into()),
                ..Default::default()
            },
        )
        .await;
        assert_eq!(open_end.byte_length, Some(262_144), "{spec}");
        assert_eq!(open_end.range, Some((start, 262_143)), "{spec}");
        assert_eq!(
            drain_stream(open_end).await,
            plain[start as usize..],
            "{spec}"
        );
    }

    // 4. Re-probe with unknown total and send Range: bytes=0-<u64::MAX>: never overflows.
    core.clear_ephemeral_account_caches("one");
    let huge_end = open_channels_target(
        &core,
        Some(&tid_str),
        None,
        MomentMediaRangeRequest {
            range: Some(format!("bytes=0-{}", u64::MAX)),
            ..Default::default()
        },
    )
    .await;
    assert_eq!(huge_end.byte_length, Some(262_144));
    assert_eq!(huge_end.range, None);
    assert_eq!(drain_stream(huge_end).await, plain);
}
