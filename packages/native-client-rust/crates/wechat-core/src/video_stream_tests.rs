//! Integration tests for unified on-demand HTTP Range streaming of Channels
//! and regular videos across Chat (`/download`, `tp_media`), Favorites
//! (`/downloadstorage`), and Moments (ISAAC-64 prefix-encrypted HTTPS).
//!
//! Ciphertext fixtures for AES-128-ECB were produced independently with
//! `openssl enc -aes-128-ecb -K 2b7e151628aed2a6abf7158809cf4f3c -nosalt`
//! over a synthetic 96,059-byte non-faststart MP4 (`ftyp` + `mdat` + `moov`
//! at EOF), not by this repository's encoder.
use super::*;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wechat_media::channels::{
    apply_channels_prefix, channels_prefix_keystream, CHANNELS_PREFIX_BYTES,
};
use wechat_profile::{
    FavoriteDetail, FavoriteItemChange, MessageProjection, MomentObject, MomentTimeline, RawFields,
    SqlValue, WriteOptions,
};
use wechat_protocol::media::{pack_cdn, unpack_cdn, CdnFields, LargeCdnRoute};
use wechat_protocol::transport::{
    AsyncHttpBodySink, Clock, HttpMethod, HttpRequest, HttpResponse, HttpResponseHead,
    HttpTransport, ProtocolTransport, StreamTransport, TransportFuture,
};
use wechat_protocol::{AccountState, ChannelsMedia, ChannelsPost};
use wechat_store::Store;

const BIG: u64 = 1 << 63;
const NIST_AES128_KEY_HEX: &str = "2b7e151628aed2a6abf7158809cf4f3c";
const HEAD_32_HEX: &str = "000000186674797069736f6d0000020069736f6d6d703431000177086d646174";
const CT_HEAD_32_HEX: &str = "45cf1d04df2e6e7c36b273f2a93e15c58e43477a1b5342b08eafad16f0adfed2";
const MDAT_BLOCK_16_HEX: &str = "101112131415161718191a1b1c1d1e1f";
const CT_MDAT_16_HEX: &str = "c84af0b613435d5d9182801a9bd9320b";
const MOOV_27_HEX: &str = "0000001b6d6f6f766d7668645f6e6f6e6661737473746172742121";
const CT_MOOV_32_HEX: &str = "105a312a64754cf1b7fb32ffbcb291b9f765fae2652bd16f5b75db08d3cb1e1f";
const LARGE_MDAT_BLOCKS: usize = 6000;

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// 96,059-byte synthetic non-faststart MP4 (`moov` at EOF) and its independent
/// OpenSSL AES-128-ECB + PKCS#7 ciphertext (96,064 bytes).
fn nonfaststart_aes_fixture() -> (Vec<u8>, Vec<u8>) {
    let head = hex_bytes(HEAD_32_HEX);
    let ct_head = hex_bytes(CT_HEAD_32_HEX);
    let mdat = hex_bytes(MDAT_BLOCK_16_HEX);
    let ct_mdat = hex_bytes(CT_MDAT_16_HEX);
    let moov = hex_bytes(MOOV_27_HEX);
    let ct_moov = hex_bytes(CT_MOOV_32_HEX);
    let mut plain = Vec::with_capacity(head.len() + mdat.len() * LARGE_MDAT_BLOCKS + moov.len());
    plain.extend_from_slice(&head);
    for _ in 0..LARGE_MDAT_BLOCKS {
        plain.extend_from_slice(&mdat);
    }
    plain.extend_from_slice(&moov);
    let mut ct =
        Vec::with_capacity(ct_head.len() + ct_mdat.len() * LARGE_MDAT_BLOCKS + ct_moov.len());
    ct.extend_from_slice(&ct_head);
    for _ in 0..LARGE_MDAT_BLOCKS {
        ct.extend_from_slice(&ct_mdat);
    }
    ct.extend_from_slice(&ct_moov);
    (plain, ct)
}

/// 200 KiB synthetic non-faststart MP4 (`ftyp` + `mdat` + `moov` at EOF).
fn nonfaststart_sns_mp4(total_size: usize) -> Vec<u8> {
    assert!(total_size > CHANNELS_PREFIX_BYTES + 64);
    let moov = b"\x00\x00\x00\x24moovmvhd_sns_nonfaststart_eof___";
    let head_len = 24 + 16;
    let mdat_len = total_size - head_len - moov.len();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&(mdat_len as u64 + 16).to_be_bytes());
    for i in 0..mdat_len {
        out.push(((i * 31 + 11) % 251) as u8);
    }
    out.extend_from_slice(moov);
    assert_eq!(out.len(), total_size);
    out
}

fn cdn_int(fields: &CdnFields, key: &str) -> u64 {
    std::str::from_utf8(fields.get(key).unwrap())
        .unwrap()
        .parse()
        .unwrap()
}

struct TestClock;
impl Clock for TestClock {
    fn unix_time_secs(&self) -> Result<u32> {
        Ok(1_790_000_000)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_790_000_000_000)
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: Duration) -> TransportFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct UnusedStreams;
impl StreamTransport for UnusedStreams {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn wechat_protocol::transport::AsyncByteStream>>> {
        Box::pin(async { anyhow::bail!("unexpected raw stream connect in HTTP test") })
    }
}

/// Multi-carrier mock HTTP transport serving AES-128-ECB CDN (`/download` &
/// `/downloadstorage`), WeCom `tp_media`, Channels streaming, and Moments
/// ISAAC-64 HTTPS (with simulated `xor_from_0` in-prefix quirk).
struct MultiCarrierHttp {
    aes_ct: Vec<u8>,
    sns_plain: Vec<u8>,
    sns_key: u64,
    channels_ct: Vec<u8>,
    reject_out_of_order: AtomicBool,
    expire_chat_cdn: AtomicBool,
    probe_delay_ms: AtomicUsize,
    cdn_ranges: Mutex<Vec<(String, u64, u64)>>,
    http_ranges: Mutex<Vec<(String, Option<String>)>>,
}

impl MultiCarrierHttp {
    fn serve_cdn_post(&self, req: HttpRequest) -> Result<HttpResponse> {
        let fields = unpack_cdn(&req.body)?;
        let seq = cdn_int(&fields, "seq");
        let start = cdn_int(&fields, "rangestart");
        let req_end = cdn_int(&fields, "rangeend");
        let path = req.url.path().to_owned();
        self.cdn_ranges
            .lock()
            .unwrap()
            .push((path.clone(), start, req_end));

        if path == "/download" && self.expire_chat_cdn.load(Ordering::SeqCst) {
            let mut reply = CdnFields::new();
            reply.insert("retcode".into(), b"-5103017".to_vec());
            return Ok(HttpResponse {
                status: 400,
                headers: vec![("x-retcode".into(), "-5103017".into())],
                body: pack_cdn(&reply)?,
            });
        }

        let total = self.aes_ct.len() as u64;
        if self.reject_out_of_order.load(Ordering::SeqCst) && start > 64 * 1024 {
            let chunk_end = (64 * 1024 - 1).min(total - 1);
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"1".to_vec());
            reply.insert("seq".into(), seq.to_string().into_bytes());
            reply.insert("retcode".into(), b"0".to_vec());
            reply.insert("rangestart".into(), b"0".to_vec());
            reply.insert("rangeend".into(), chunk_end.to_string().into_bytes());
            reply.insert("totalsize".into(), total.to_string().into_bytes());
            reply.insert(
                "filedata".into(),
                self.aes_ct[..=chunk_end as usize].to_vec(),
            );
            return Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            });
        }

        let end = req_end.min(total - 1);
        let mut reply = CdnFields::new();
        reply.insert("ver".into(), b"1".to_vec());
        reply.insert("seq".into(), seq.to_string().into_bytes());
        reply.insert("retcode".into(), b"0".to_vec());
        reply.insert("rangestart".into(), start.to_string().into_bytes());
        reply.insert("rangeend".into(), end.to_string().into_bytes());
        reply.insert("totalsize".into(), total.to_string().into_bytes());
        reply.insert(
            "filedata".into(),
            self.aes_ct[start as usize..=end as usize].to_vec(),
        );
        Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: pack_cdn(&reply)?,
        })
    }

    fn serve_tp_get(&self, req: &HttpRequest) -> HttpResponse {
        let range = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.clone());
        self.http_ranges
            .lock()
            .unwrap()
            .push((req.url.as_str().to_owned(), range.clone()));
        if self.reject_out_of_order.load(Ordering::SeqCst) {
            return HttpResponse {
                status: 200,
                headers: vec![
                    ("x-errno".into(), "0".into()),
                    ("content-length".into(), self.aes_ct.len().to_string()),
                ],
                body: self.aes_ct.clone(),
            };
        }
        let total = self.aes_ct.len();
        let (start, end) = match range.as_deref() {
            Some(spec) => {
                let (s, e) = spec
                    .strip_prefix("bytes=")
                    .unwrap()
                    .split_once('-')
                    .unwrap();
                let s: usize = s.parse().unwrap();
                let e = e.parse::<usize>().unwrap().min(total - 1);
                (s, e)
            }
            None => (0, total - 1),
        };
        let body = self.aes_ct[start..=end].to_vec();
        HttpResponse {
            status: 206,
            headers: vec![
                ("x-errno".into(), "0".into()),
                (
                    "content-range".into(),
                    format!("bytes {start}-{end}/{total}"),
                ),
                ("content-length".into(), body.len().to_string()),
            ],
            body,
        }
    }

    fn serve_sns_or_channels_stream(&self, req: HttpRequest) -> (HttpResponseHead, Vec<u8>) {
        let range = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.clone());
        self.http_ranges
            .lock()
            .unwrap()
            .push((req.url.as_str().to_owned(), range.clone()));
        let is_sns = req.url.host_str() == Some("sns.video.qq.com");
        if is_sns {
            let total = self.sns_plain.len();
            if self.reject_out_of_order.load(Ordering::SeqCst) {
                let mut full = self.sns_plain.clone();
                let ks = channels_prefix_keystream(self.sns_key);
                apply_channels_prefix(&mut full, 0, &ks);
                let head = HttpResponseHead {
                    status: 200,
                    headers: vec![
                        ("content-type".into(), "video/mp4".into()),
                        ("content-length".into(), total.to_string()),
                        ("x-encflag".into(), "1".into()),
                        ("x-enclen".into(), CHANNELS_PREFIX_BYTES.to_string()),
                    ],
                };
                return (head, full);
            }
            let (start, end) = match range.as_deref() {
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
                    (s, e)
                }
                None => (0, total - 1),
            };
            let mut body = self.sns_plain[start..=end].to_vec();
            // Simulate observed WeChat CDN xor_from_0 quirk on in-prefix ranges.
            let enc_len = if start < CHANNELS_PREFIX_BYTES {
                let ks = channels_prefix_keystream(self.sns_key);
                let n = (CHANNELS_PREFIX_BYTES - start).min(body.len());
                apply_channels_prefix(&mut body[..n], 0, &ks);
                CHANNELS_PREFIX_BYTES
            } else {
                0
            };
            let head = HttpResponseHead {
                status: 206,
                headers: vec![
                    ("content-type".into(), "video/mp4".into()),
                    (
                        "content-range".into(),
                        format!("bytes {start}-{end}/{total}"),
                    ),
                    ("content-length".into(), body.len().to_string()),
                    (
                        "x-encflag".into(),
                        if enc_len > 0 { "1" } else { "0" }.into(),
                    ),
                    ("x-enclen".into(), enc_len.to_string()),
                    ("x-snsvideoflag".into(), "xV1".into()),
                    ("x-snsvideoticket".into(), "ticket-abc".into()),
                ],
            };
            return (head, body);
        }

        let total = self.channels_ct.len();
        let (start, end) = match range.as_deref() {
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
                (s, e)
            }
            None => (0, total - 1),
        };
        let status = if range.is_none() || (start == 0 && end + 1 == total) {
            200
        } else {
            206
        };
        let mut body = self.channels_ct[start..=end].to_vec();
        if status == 206 && start > 0 && start < CHANNELS_PREFIX_BYTES {
            let n = (CHANNELS_PREFIX_BYTES - start).min(body.len());
            for b in &mut body[..n] {
                *b ^= 0xFF;
            }
        }
        let mut headers = vec![
            ("content-type".into(), "video/mp4".into()),
            ("x-errno".into(), "0".into()),
            ("content-length".into(), body.len().to_string()),
        ];
        if status == 206 {
            headers.push((
                "content-range".into(),
                format!("bytes {start}-{end}/{total}"),
            ));
        }
        (HttpResponseHead { status, headers }, body)
    }
}

impl HttpTransport for MultiCarrierHttp {
    fn send<'a>(&'a self, req: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            let delay = self.probe_delay_ms.load(Ordering::SeqCst) as u64;
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            if req.method == HttpMethod::Post {
                return self.serve_cdn_post(req);
            }
            if req.url.host_str() == Some("wwfile.work.weixin.qq.com") {
                return Ok(self.serve_tp_get(&req));
            }
            let (head, body) = self.serve_sns_or_channels_stream(req);
            Ok(HttpResponse {
                status: head.status,
                headers: head.headers,
                body,
            })
        })
    }

    fn send_streaming_async<'a>(
        &'a self,
        req: HttpRequest,
        sink: &'a mut dyn AsyncHttpBodySink,
    ) -> TransportFuture<'a, Result<HttpResponseHead>> {
        Box::pin(async move {
            let delay = self.probe_delay_ms.load(Ordering::SeqCst) as u64;
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let (head, body) = self.serve_sns_or_channels_stream(req);
            sink.head(&head).await?;
            for piece in body.chunks(16_384) {
                sink.chunk(piece).await?;
            }
            Ok(head)
        })
    }
}

struct MultiCarrierUpstream {
    http: Arc<MultiCarrierHttp>,
    cdn_config_calls: AtomicUsize,
    channels_resolve_calls: AtomicUsize,
    channels_resolve_delay_ms: AtomicUsize,
    channels_seen_ticket_lifetimes: Mutex<Vec<Option<u64>>>,
    fail_channels_unavailable: AtomicBool,
}

impl crate::upstream::Upstream for MultiCarrierUpstream {
    fn kind(&self) -> crate::upstream::UpstreamKind {
        crate::upstream::UpstreamKind::Native
    }

    fn protocol_transport(&self) -> Option<ProtocolTransport> {
        Some(ProtocolTransport::new(
            Arc::new(UnusedStreams),
            self.http.clone(),
            Arc::new(TestClock),
        ))
    }

    fn public_media_http(&self) -> Option<Arc<dyn HttpTransport>> {
        Some(self.http.clone())
    }

    fn resolve_cdn_config(
        &self,
        _state: &mut AccountState,
        _route: Option<LargeCdnRoute>,
    ) -> Result<CdnConfig> {
        self.cdn_config_calls.fetch_add(1, Ordering::SeqCst);
        Ok(CdnConfig {
            version: 1,
            uin: 7,
            auth_key: b"synthetic-auth".to_vec(),
            client_version: 0x04010d1a,
            client_os_type: "linux".into(),
            server_ips: vec![Ipv4Addr::new(93, 184, 216, 34)],
            location: None,
            front_id: 0,
        })
    }

    fn media_transport_route(
        &self,
        state: &mut AccountState,
        route: Option<LargeCdnRoute>,
    ) -> Result<Box<dyn crate::upstream::media::MediaTransport>> {
        let config = self.resolve_cdn_config(state, route)?;
        let transport = self.protocol_transport().expect("protocol transport");
        Ok(Box::new(crate::upstream::media::NativeMediaTransport::new(
            config, &transport,
        )?))
    }

    fn resolve_channels_media(
        &self,
        state: &mut AccountState,
        post: &ChannelsPost,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<ChannelsMedia> {
        let mut ticket = None;
        self.resolve_channels_media_with_ticket(state, post, &mut ticket, checkpoint)
            .map(|(media, _)| media)
    }

    fn resolve_channels_media_with_ticket(
        &self,
        _state: &mut AccountState,
        _post: &ChannelsPost,
        cached_ticket: &mut Option<wechat_protocol::ChannelsTicket>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<(ChannelsMedia, bool)> {
        checkpoint()?;
        let delay = self.channels_resolve_delay_ms.load(Ordering::SeqCst) as u64;
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        self.channels_resolve_calls.fetch_add(1, Ordering::SeqCst);
        self.channels_seen_ticket_lifetimes
            .lock()
            .unwrap()
            .push(cached_ticket.as_ref().and_then(|t| t.lifetime_seconds));
        if self.fail_channels_unavailable.load(Ordering::SeqCst) {
            anyhow::bail!(codes::CHANNELS_POST_UNAVAILABLE);
        }
        let refreshed = cached_ticket.is_none();
        if refreshed {
            *cached_ticket = Some(wechat_protocol::ChannelsTicket::for_tests(Some(300)));
        }
        Ok((
            ChannelsMedia::for_tests(
                "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=chat-ch",
                "&token=t1",
                4242,
                Some(99 * 1024 * 1024),
            ),
            refreshed,
        ))
    }
}

struct VideoStreamHarness {
    _tmp: tempfile::TempDir,
    core: Arc<Core>,
    http: Arc<MultiCarrierHttp>,
    upstream: Arc<MultiCarrierUpstream>,
    location: wechat_profile::ProfileLocation,
    keys: wechat_profile::KeyFile,
    aes_plain: Vec<u8>,
    sns_plain: Vec<u8>,
}

fn setup_core() -> VideoStreamHarness {
    let (aes_plain, aes_ct) = nonfaststart_aes_fixture();
    let sns_plain = nonfaststart_sns_mp4(200 * 1024);
    let mut channels_ct = sns_plain.clone();
    apply_channels_prefix(&mut channels_ct, 0, &channels_prefix_keystream(4242));

    let http = Arc::new(MultiCarrierHttp {
        aes_ct,
        sns_plain: sns_plain.clone(),
        sns_key: 1,
        channels_ct,
        reject_out_of_order: AtomicBool::new(false),
        expire_chat_cdn: AtomicBool::new(false),
        probe_delay_ms: AtomicUsize::new(0),
        cdn_ranges: Mutex::new(Vec::new()),
        http_ranges: Mutex::new(Vec::new()),
    });
    let upstream = Arc::new(MultiCarrierUpstream {
        http: http.clone(),
        cdn_config_calls: AtomicUsize::new(0),
        channels_resolve_calls: AtomicUsize::new(0),
        channels_resolve_delay_ms: AtomicUsize::new(0),
        channels_seen_ticket_lifetimes: Mutex::new(Vec::new()),
        fail_channels_unavailable: AtomicBool::new(false),
    });

    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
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
    core.test_managed_profile("one", &state).unwrap();
    let (location, keys) = core.profile_location_keys("one").unwrap();
    store.put_runtime("one", "desired", b"connected").unwrap();
    store
        .mark_validated_if_active("one", &core.ownership_generation)
        .unwrap();

    VideoStreamHarness {
        _tmp: tmp,
        core,
        http,
        upstream,
        location,
        keys,
        aes_plain,
        sns_plain,
    }
}

fn project_message(
    location: &wechat_profile::ProfileLocation,
    keys: &wechat_profile::KeyFile,
    server_id: &str,
    local_type: i64,
    xml: &str,
) -> String {
    let sort_seq = 1_790_000_000_000 + server_id.parse::<i64>().unwrap();
    let mut fields = RawFields::new();
    for (k, v) in [
        ("local_type", local_type),
        ("sort_seq", sort_seq),
        ("create_time", 1_790_000_000),
        ("status", 3),
        ("upload_status", 0),
        ("download_status", 0),
        ("server_seq", 1),
        ("origin_source", 0),
        ("WCDB_CT_message_content", 0),
        ("WCDB_CT_source", 0),
    ] {
        fields.insert(k.into(), SqlValue::Integer(v.to_string()));
    }
    fields.insert("message_content".into(), SqlValue::Text(xml.into()));
    fields.insert("source".into(), SqlValue::Text(String::new()));
    fields.insert("compress_content".into(), SqlValue::Text(String::new()));
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: format!("video-stream-test-{server_id}"),
    };
    let applied = wechat_profile::apply_message_projection(
        location,
        keys,
        &MessageProjection {
            peer: "wxid_peer".into(),
            sender: "wxid_peer".into(),
            from: "wxid_peer".into(),
            to: "wxid_self".into(),
            server_message_id: server_id.into(),
            fields,
            packed_other_fields: vec![],
        },
        &options,
    )
    .unwrap();
    crate::message_id(&applied.source_id).unwrap()
}

async fn collect_stream(
    stream: MomentMediaStream,
) -> (Option<u64>, Option<(u64, u64)>, String, Vec<u8>) {
    match stream {
        MomentMediaStream::Stream(mut body) => {
            let mut out = Vec::new();
            while let Some(chunk) = body.rx.recv().await {
                out.extend_from_slice(&chunk.unwrap());
            }
            (body.byte_length, body.range, body.etag, out)
        }
        MomentMediaStream::Bytes(bytes) => {
            let len = bytes.bytes.len() as u64;
            (
                Some(len),
                None,
                format!("\"{}\"", bytes.sha256),
                bytes.bytes,
            )
        }
        other => panic!(
            "unexpected stream variant: {:?}",
            std::mem::discriminant(&other)
        ),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_regular_video_streams_nonfaststart_moov_without_writing_disk_and_falls_back_on_range_unsupported(
) {
    let VideoStreamHarness {
        _tmp,
        core,
        upstream,
        location,
        keys,
        aes_plain: plain,
        ..
    } = setup_core();
    let msg_id = project_message(
        &location,
        &keys,
        "7001",
        43,
        &format!(
            "<msg><videomsg cdnvideourl=\"chat-vid-1\" cdnthumburl=\"chat-thumb-1\" \
             cdnthumbaeskey=\"{NIST_AES128_KEY_HEX}\" cdnthumblength=\"4096\" \
             aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\"/></msg>",
            plain.len()
        ),
    );
    let assets = core.media("one").assets(vec![msg_id]).await.unwrap();
    let list = assets[0].1.as_ref().unwrap();
    let thumb = list
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant == crate::MediaVariant::Thumbnail)
        .expect("video thumbnail asset");
    assert!(
        core.try_video_asset_stream("one", &thumb.id, MomentMediaRangeRequest::default())
            .await
            .unwrap()
            .is_none(),
        "uncached video thumbnail must never stream as video/mp4"
    );
    let video = list
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap();
    let asset_id = video.id.clone();

    // 1. HEAD probes 64 KiB + 16 B EOF without touching middle blocks.
    let head = core
        .try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                head_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (head_len, head_range, etag, head_body) = collect_stream(head).await;
    assert_eq!(head_len, Some(plain.len() as u64));
    assert_eq!(head_range, None);
    assert!(head_body.is_empty());

    // 2. Suffix seek straight to EOF `moov` box (last 27 bytes) returns 206 with exact bytes.
    let moov_stream = core
        .try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                range: Some("bytes=-27".into()),
                if_range: Some(etag.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (len, range, moov_etag, moov_bytes) = collect_stream(moov_stream).await;
    assert_eq!(len, Some(plain.len() as u64));
    assert_eq!(
        range,
        Some((plain.len() as u64 - 27, plain.len() as u64 - 1))
    );
    assert_eq!(moov_etag, etag);
    assert_eq!(&moov_bytes[4..8], b"moov");
    assert_eq!(moov_bytes, plain[plain.len() - 27..]);
    assert_eq!(upstream.cdn_config_calls.load(Ordering::SeqCst), 1);

    // 3. Open-ended `bytes=0-` returns 206 with identical ETag and full plaintext.
    let open = core
        .try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                range: Some("bytes=0-".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (_, open_range, open_etag, open_bytes) = collect_stream(open).await;
    assert_eq!(open_range, Some((0, plain.len() as u64 - 1)));
    assert_eq!(open_etag, etag);
    assert_eq!(open_bytes, plain);

    // 4. Conditional 304 and 416.
    assert!(matches!(
        core.try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                if_none_match: Some(etag.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap(),
        MomentMediaStream::NotModified { .. }
    ));
    assert!(matches!(
        core.try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                range: Some(format!("bytes={}-", plain.len())),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap(),
        MomentMediaStream::RangeNotSatisfiable { .. }
    ));

    // 5. Streaming NEVER writes partial bytes to sidecar or official profile.
    assert!(!core.store.media_asset_cached("one", &asset_id).unwrap());
    assert!(core
        .store
        .media_asset_profile_key("one", &asset_id)
        .unwrap()
        .is_none());

    // 6. Core::shutdown() clears all ephemeral video caches.
    core.shutdown();
    assert!(core.channels_sources.lock().unwrap().regular.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_regular_video_expiry_and_range_unsupported_verified_fallback() {
    let VideoStreamHarness {
        _tmp,
        core,
        http,
        location,
        keys,
        aes_plain: plain,
        ..
    } = setup_core();
    let msg_id = project_message(
        &location,
        &keys,
        "7009",
        43,
        &format!(
            "<msg><videomsg cdnvideourl=\"chat-vid-fb\" aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\"/></msg>",
            plain.len()
        ),
    );
    let assets = core.media("one").assets(vec![msg_id]).await.unwrap();
    let asset_id = assets[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();

    // Expiry (-5103017) maps cleanly to MEDIA_EXPIRED.
    http.expire_chat_cdn.store(true, Ordering::SeqCst);
    let err = core
        .try_video_asset_stream("one", &asset_id, MomentMediaRangeRequest::default())
        .await
        .err()
        .expect("expired CDN video must fail");
    assert!(codes::MEDIA_EXPIRED.is_in(&err), "got {err:#}");

    // RangeUnsupported falls back cleanly to the O(1)-RAM MD5-verified
    // download worker, caching the verified video on disk and returning
    // `Ok(None)` so this and every subsequent range request serves from disk.
    http.expire_chat_cdn.store(false, Ordering::SeqCst);
    http.reject_out_of_order.store(true, Ordering::SeqCst);
    let fallback = core
        .try_video_asset_stream(
            "one",
            &asset_id,
            MomentMediaRangeRequest {
                range: Some("bytes=0-1".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        fallback.is_none(),
        "RangeUnsupported fallback must populate verified disk cache and hand off to disk serving"
    );
    assert_eq!(
        core.media_asset("one", &asset_id).unwrap().state,
        "available"
    );
    assert_eq!(core.media_content("one", &asset_id).unwrap().bytes, plain);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_channels_and_tp_media_videos_stream_on_demand() {
    let VideoStreamHarness {
        _tmp,
        core,
        location,
        keys,
        aes_plain,
        sns_plain,
        ..
    } = setup_core();

    let ch_msg = project_message(
        &location,
        &keys,
        "7002",
        (51i64 << 32) | 49,
        concat!(
            "<msg><appmsg><type>51</type><title>Clip</title><finderFeed>",
            "<objectId>9000000000000000201</objectId>",
            "<objectNonceId>5555555555_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>Chat Channels</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<videoPlayDuration>60</videoPlayDuration></media></mediaList>",
            "</finderFeed></appmsg></msg>",
        ),
    );
    let ch_assets = core.media("one").assets(vec![ch_msg]).await.unwrap();
    let ch_video_id = ch_assets[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video)
        .unwrap()
        .id
        .clone();
    let ch_stream = core
        .try_video_asset_stream(
            "one",
            &ch_video_id,
            MomentMediaRangeRequest {
                range: Some("bytes=8-39".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (ch_len, ch_range, _, ch_bytes) = collect_stream(ch_stream).await;
    assert_eq!(ch_len, Some(sns_plain.len() as u64));
    assert_eq!(ch_range, Some((8, 39)));
    assert_eq!(ch_bytes, sns_plain[8..=39]);
    assert!(!core.store.media_asset_cached("one", &ch_video_id).unwrap());

    let tp_msg = project_message(
        &location,
        &keys,
        "7003",
        43,
        &format!(
            "<msg><videomsg aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\" \
             tpvideourl=\"https://wwfile.work.weixin.qq.com/vid.enc\" tpauthkey=\"3044020100043d\"/></msg>",
            aes_plain.len()
        ),
    );
    let tp_assets = core.media("one").assets(vec![tp_msg]).await.unwrap();
    let tp_video_id = tp_assets[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video)
        .unwrap()
        .id
        .clone();
    let tp_stream = core
        .try_video_asset_stream(
            "one",
            &tp_video_id,
            MomentMediaRangeRequest {
                range: Some("bytes=-27".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (_, _, _, tp_bytes) = collect_stream(tp_stream).await;
    assert_eq!(tp_bytes, aes_plain[aes_plain.len() - 27..]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favorites_regular_video_streams_nonfaststart_moov_and_falls_back_on_range_unsupported() {
    let VideoStreamHarness {
        _tmp,
        core,
        http,
        location,
        keys,
        aes_plain,
        ..
    } = setup_core();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "video-stream-fav".into(),
    };
    let fav_xml = format!(
        "<favitem type=\"4\"><title>Fav Video</title><datalist count=\"1\">\
         <dataitem datatype=\"4\" dataid=\"fav-vid-data-1\"><datafmt>mp4</datafmt>\
         <cdn_dataurl>fav-cdn-id-1</cdn_dataurl><cdn_datakey>{NIST_AES128_KEY_HEX}</cdn_datakey>\
         <fullsize>{}</fullsize></dataitem></datalist></favitem>",
        aes_plain.len()
    );
    wechat_profile::apply_favorite_item_page(
        &location,
        &keys,
        &[FavoriteItemChange {
            id: 55,
            item_type: 4,
            flag: 0,
            update_time: 1_790_000_001,
            update_seq: 55,
        }],
        &[55],
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[FavoriteDetail {
            id: 55,
            flag: 0,
            update_time: 1_790_000_001,
            update_seq: 55,
            edit_count: 1,
            xml: fav_xml,
        }],
        &options,
    )
    .unwrap();
    let fav_assets = core
        .media("one")
        .favorite_item_assets(55, "fav-vid-data-1")
        .await
        .unwrap();
    let fav_video_id = fav_assets
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video)
        .unwrap()
        .id
        .clone();
    let fav_stream = core
        .try_video_asset_stream(
            "one",
            &fav_video_id,
            MomentMediaRangeRequest {
                range: Some("bytes=-27".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
    let (fav_len, fav_range, _, fav_bytes) = collect_stream(fav_stream).await;
    assert_eq!(fav_len, Some(aes_plain.len() as u64));
    assert_eq!(
        fav_range,
        Some((aes_plain.len() as u64 - 27, aes_plain.len() as u64 - 1))
    );
    assert_eq!(fav_bytes, aes_plain[aes_plain.len() - 27..]);
    assert!(!core.store.media_asset_cached("one", &fav_video_id).unwrap());

    core.forget_channels_sources("one");
    http.reject_out_of_order.store(true, Ordering::SeqCst);
    let fav_fb = core
        .try_video_asset_stream(
            "one",
            &fav_video_id,
            MomentMediaRangeRequest {
                range: Some("bytes=0-1".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        fav_fb.is_none(),
        "Favorites RangeUnsupported fallback must populate verified disk cache and hand off to disk serving"
    );
    assert_eq!(
        core.media_asset("one", &fav_video_id).unwrap().state,
        "available"
    );
    assert_eq!(
        core.media_content("one", &fav_video_id).unwrap().bytes,
        aes_plain
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moments_regular_video_streams_with_isaac_prefix_and_falls_back_on_range_unsupported() {
    let VideoStreamHarness {
        _tmp,
        core,
        http,
        location,
        keys,
        sns_plain,
        ..
    } = setup_core();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "video-stream-moments".into(),
    };
    let tid = BIG + 920;
    let sns_xml = concat!(
        "<TimelineObject><username>wxid_friend</username><ContentObject><contentStyle>15</contentStyle>",
        "<mediaList><media><id>m_vid_1</id><type>6</type>",
        "<url type=\"1\" key=\"0\" enc_idx=\"0\">https://sns.video.qq.com/102/20202/snsvideodownload?filekey=1</url>",
        "<thumb type=\"1\">https://sns.video.qq.com/thumb.jpg</thumb>",
        "<enc key=\"1\">1</enc>",
        "</media></mediaList></ContentObject></TimelineObject>",
    );
    let row = wechat_profile::stage_moment(
        &MomentObject {
            id: tid,
            create_time: 1_790_000_010,
            object_desc: sns_xml.as_bytes().to_vec(),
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

    // Non-zero in-prefix range (8..=39) is decrypted cleanly from cached prefix (no xor_from_0 corruption).
    let tid_str = tid.to_string();
    let sns_in_prefix = core
        .moment_media_stream(
            "one",
            &tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=8-39".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (sns_len, sns_range, sns_etag, sns_prefix_bytes) = collect_stream(sns_in_prefix).await;
    assert_eq!(sns_len, Some(sns_plain.len() as u64));
    assert_eq!(sns_range, Some((8, 39)));
    assert_eq!(sns_prefix_bytes, sns_plain[8..=39]);

    // Suffix seek straight to EOF `moov` box returns exact bytes and matching ETag.
    let sns_moov = core
        .moment_media_stream(
            "one",
            &tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=-36".into()),
                if_range: Some(sns_etag.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (_, _, sns_moov_etag, sns_moov_bytes) = collect_stream(sns_moov).await;
    assert_eq!(sns_moov_etag, sns_etag);
    assert_eq!(&sns_moov_bytes[4..8], b"moov");
    assert_eq!(sns_moov_bytes, sns_plain[sns_plain.len() - 36..]);

    // Official `cache/Sns/` stayed untouched (no partial disk writes).
    let sns_cache_dir = location.root().join("cache").join("Sns");
    assert!(
        !sns_cache_dir.exists() || std::fs::read_dir(&sns_cache_dir).unwrap().next().is_none(),
        "streaming must not persist partial files into cache/Sns/"
    );

    // Moments regular video RangeUnsupported falls back cleanly to complete download.
    core.forget_channels_sources("one");
    http.reject_out_of_order.store(true, Ordering::SeqCst);
    let sns_fb = core
        .moment_media_stream(
            "one",
            &tid_str,
            0,
            false,
            MomentMediaRangeRequest {
                range: Some("bytes=0-1".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    match sns_fb {
        MomentMediaStream::Bytes(bytes) => assert_eq!(bytes.bytes, sns_plain),
        _ => panic!("expected complete Bytes fallback on Moments RangeUnsupported"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fallback_download_exits_promptly_on_unsupported_job_and_chat_channels_uses_media_errors() {
    let VideoStreamHarness {
        _tmp,
        core,
        upstream,
        location,
        keys,
        aes_plain: plain,
        ..
    } = setup_core();

    // 1. A fallback download job that finishes in state "unsupported" must return
    //    UNSUPPORTED_MEDIA_TRANSPORT promptly instead of polling forever.
    let msg_id = project_message(
        &location,
        &keys,
        "7015",
        43,
        &format!(
            "<msg><videomsg cdnvideourl=\"chat-vid-unsup\" aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\"/></msg>",
            plain.len()
        ),
    );
    let assets = core.media("one").assets(vec![msg_id]).await.unwrap();
    let asset_id = assets[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();
    let (mut job_row, _) = core
        .store
        .create_media_job(
            "one",
            "job_unsup_1",
            &format!("download:{asset_id}"),
            &crate::media::digest(asset_id.as_bytes()),
            "download",
            &serde_json::json!({"assetId": asset_id}),
            b"",
        )
        .unwrap();
    job_row.state = "unsupported".into();
    job_row.error_code = Some("unsupported_media_transport".into());
    core.store.save_media_job("one", &job_row).unwrap();

    let err = tokio::time::timeout(
        Duration::from_secs(2),
        core.fallback_download_asset_to_cache("one", &asset_id),
    )
    .await
    .expect("unsupported fallback job must not hang")
    .unwrap_err();
    assert!(codes::UNSUPPORTED_MEDIA_TRANSPORT.is(&err), "got {err:#}");

    // 2. Chat Channels errors on /media/{id}/content map to the media error family,
    //    never leaking moment_media_* or moments_media_* codes.
    let ch_msg = project_message(
        &location,
        &keys,
        "7016",
        (51i64 << 32) | 49,
        concat!(
            "<msg><appmsg><type>51</type><title>Gone</title><finderFeed>",
            "<objectId>9000000000000000999</objectId>",
            "<objectNonceId>5555555555_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>Gone</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<videoPlayDuration>60</videoPlayDuration></media></mediaList>",
            "</finderFeed></appmsg></msg>",
        ),
    );
    let ch_assets = core.media("one").assets(vec![ch_msg]).await.unwrap();
    let ch_video_id = ch_assets[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();
    upstream
        .fail_channels_unavailable
        .store(true, Ordering::SeqCst);
    let ch_err = core
        .try_video_asset_stream("one", &ch_video_id, MomentMediaRangeRequest::default())
        .await
        .err()
        .expect("unavailable chat Channels video must fail");
    assert!(codes::MEDIA_NOT_AVAILABLE.is(&ch_err), "got {ch_err:#}");
    assert!(!codes::MOMENT_MEDIA_UNAVAILABLE.is(&ch_err));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cold_video_probes_singleflight_and_channels_ticket_reuses_and_clears() {
    let VideoStreamHarness {
        _tmp,
        core,
        http,
        upstream,
        location,
        keys,
        aes_plain,
        ..
    } = setup_core();

    // 1. Concurrent cold requests for the same Channels video deduplicate
    //    `resolve_channels_media_with_ticket` and the 128 KiB prefix probe to 1.
    let ch_msg_1 = project_message(
        &location,
        &keys,
        "7031",
        (51i64 << 32) | 49,
        concat!(
            "<msg><appmsg><type>51</type><title>One</title><finderFeed>",
            "<objectId>9000000000000001001</objectId>",
            "<objectNonceId>1111111111_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>One</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<videoPlayDuration>45</videoPlayDuration></media></mediaList>",
            "</finderFeed></appmsg></msg>",
        ),
    );
    let ch_msg_2 = project_message(
        &location,
        &keys,
        "7032",
        (51i64 << 32) | 49,
        concat!(
            "<msg><appmsg><type>51</type><title>Two</title><finderFeed>",
            "<objectId>9000000000000001002</objectId>",
            "<objectNonceId>2222222222_0_38_12_4</objectNonceId>",
            "<feedType>4</feedType><nickname>Studio</nickname><desc>Two</desc>",
            "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
            "<videoPlayDuration>45</videoPlayDuration></media></mediaList>",
            "</finderFeed></appmsg></msg>",
        ),
    );
    let ch1_id = core.media("one").assets(vec![ch_msg_1]).await.unwrap()[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();
    let ch2_id = core.media("one").assets(vec![ch_msg_2]).await.unwrap()[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();

    upstream
        .channels_resolve_delay_ms
        .store(60, Ordering::SeqCst);
    http.probe_delay_ms.store(40, Ordering::SeqCst);
    let req_01 = MomentMediaRangeRequest {
        range: Some("bytes=0-1".into()),
        ..Default::default()
    };
    let (r1, r2, r3) = tokio::join!(
        core.try_video_asset_stream("one", &ch1_id, req_01.clone()),
        core.try_video_asset_stream("one", &ch1_id, req_01.clone()),
        core.try_video_asset_stream("one", &ch1_id, req_01.clone()),
    );
    assert!(r1.unwrap().is_some());
    assert!(r2.unwrap().is_some());
    assert!(r3.unwrap().is_some());
    assert_eq!(
        upstream.channels_resolve_calls.load(Ordering::SeqCst),
        1,
        "concurrent cold Channels probes must singleflight to one resolve"
    );
    assert_eq!(
        http.http_ranges.lock().unwrap().len(),
        1,
        "concurrent cold Channels probes must issue only one CDN prefix probe"
    );

    // 2. Resolving a second distinct Channels post reuses the cached ChannelsTicket,
    //    and clearing account caches drops the cached ticket.
    upstream
        .channels_resolve_delay_ms
        .store(0, Ordering::SeqCst);
    http.probe_delay_ms.store(0, Ordering::SeqCst);
    let second = core
        .try_video_asset_stream("one", &ch2_id, req_01.clone())
        .await
        .unwrap();
    assert!(second.is_some());
    assert_eq!(
        upstream
            .channels_seen_ticket_lifetimes
            .lock()
            .unwrap()
            .as_slice(),
        &[None, Some(300)]
    );
    core.forget_channels_sources("one");
    let third = core
        .try_video_asset_stream("one", &ch2_id, req_01.clone())
        .await
        .unwrap();
    assert!(third.is_some());
    assert_eq!(
        upstream
            .channels_seen_ticket_lifetimes
            .lock()
            .unwrap()
            .as_slice(),
        &[None, Some(300), None]
    );

    // 3. Concurrent cold requests for the same regular Chat video deduplicate the
    //    CDN probe (`[0..64KiB)` + EOF block) to a single flight.
    let reg_msg = project_message(
        &location,
        &keys,
        "7033",
        43,
        &format!(
            "<msg><videomsg cdnvideourl=\"chat-vid-sf\" aeskey=\"{NIST_AES128_KEY_HEX}\" length=\"{}\"/></msg>",
            aes_plain.len()
        ),
    );
    let reg_id = core.media("one").assets(vec![reg_msg]).await.unwrap()[0]
        .1
        .as_ref()
        .unwrap()
        .iter()
        .find(|a| a.kind == crate::MediaKind::Video && a.variant != crate::MediaVariant::Thumbnail)
        .unwrap()
        .id
        .clone();
    http.cdn_ranges.lock().unwrap().clear();
    http.probe_delay_ms.store(50, Ordering::SeqCst);
    let (v1, v2, v3) = tokio::join!(
        core.try_video_asset_stream("one", &reg_id, req_01.clone()),
        core.try_video_asset_stream("one", &reg_id, req_01.clone()),
        core.try_video_asset_stream("one", &reg_id, req_01),
    );
    assert!(v1.unwrap().is_some());
    assert!(v2.unwrap().is_some());
    assert!(v3.unwrap().is_some());
    assert_eq!(
        http.cdn_ranges.lock().unwrap().len(),
        2,
        "concurrent cold regular video probes must issue only one head + EOF probe pair"
    );
}
