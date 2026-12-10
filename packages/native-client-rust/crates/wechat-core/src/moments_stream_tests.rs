use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use wechat_media::channels::{apply_channels_prefix, channels_prefix_keystream};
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
    let plain_head = huge_mp4_head(HUGE_TOTAL, 65_536);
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
    assert_eq!(drain_stream(body).await, fx.plain_head);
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
