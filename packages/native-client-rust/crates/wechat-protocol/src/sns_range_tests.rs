//! Unit tests for Moments `cmd = 10005` and direct-HTTPS ISAAC-64 range readers.
//!
//! Uses the independent Bob Jenkins ISAAC-64 reference vector (`seed = 1`,
//! first 64 bytes and 128 KiB SHA-256 checked against
//! `wechat-media/tests/fixtures/channels-prefix-vectors.json`) over a synthetic
//! non-faststart MP4 (`ftyp` + `mdat` + `moov` at EOF), and simulates the live-
//! measured server `xor_from_0` prefix quirk on non-zero in-prefix requests.
use super::*;
use crate::media::RangeUnsupported;
use crate::moments::{SnsMediaKind, SnsMediaSource};
use crate::transport::{
    AsyncByteStream, Clock, HttpMethod, HttpRequest, HttpResponse, HttpTransport, ReadOutcome,
    StreamTransport, TransportFuture,
};
use std::sync::{Arc, Mutex};
use wechat_media::channels::CHANNELS_PREFIX_BYTES;
use wechat_media::isaac64::Isaac64Keystream;

/// First 64 bytes of the independent ISAAC-64 reference keystream for seed = 1
/// (from `wechat-media/tests/fixtures/channels-prefix-vectors.json`).
const ISAAC64_SEED1_FIRST64_HEX: &str =
    "e19ed5d2ca98af2da7a18d07cab39b52a0ab0232d180af1472b36dcf1af5e46feec16938b4f998bf9670cac455266b7798fbb5a446e47c37d55717c8e4901d40";
const ISAAC64_SEED1_PREFIX_SHA256: &str =
    "39d98f5b25cc52f0996f7ef9e1022156cb029901be6a11ebbdd7469c6ffd5839";

const TEST_UIN: u32 = 10_002;
const TEST_SNS_URL: &str =
    "http://snsvideo.c2c.wechat.com/102/20202/snsvideodownload?encfilekey=synthetic&token=tok&idx=1";
const TEST_HTTPS_URL: &str =
    "https://szzjwxsns.video.qq.com/102/20202/snsvideodownload?encfilekey=synthetic&token=tok&idx=1";

fn hex_decode(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Synthetic 196,640-byte non-faststart MP4 (`ftyp` at 0, `mdat` spanning
/// `[24..196_608)`, `moov` at EOF `[196_608..196_640)`).
fn synthetic_nonfaststart_mp4() -> Vec<u8> {
    let mut out = Vec::with_capacity(196_640);
    // 24-byte ftyp box
    out.extend_from_slice(&24u32.to_be_bytes());
    out.extend_from_slice(b"ftypisom\0\0\x02\0isommp41");
    // mdat header + payload up to 196_608
    let mdat_len = (196_608 - 24) as u32;
    out.extend_from_slice(&mdat_len.to_be_bytes());
    out.extend_from_slice(b"mdat");
    for i in 0..(196_608 - 32) {
        out.push(((i * 31 + 17) & 0xff) as u8);
    }
    // 32-byte moov box at EOF (4-byte size + 28-byte tag/payload)
    out.extend_from_slice(&32u32.to_be_bytes());
    out.extend_from_slice(b"moovmvhd_sns_eof_nonfaststar");
    assert_eq!(out.len(), 196_640);
    out
}

fn reference_seed1_keystream() -> Vec<u8> {
    let mut ks = vec![0u8; CHANNELS_PREFIX_BYTES];
    Isaac64Keystream::new(1).apply(&mut ks);
    assert_eq!(&ks[..64], hex_decode(ISAAC64_SEED1_FIRST64_HEX).as_slice());
    assert_eq!(
        hex::encode(crate::crypto::sha256(&ks)),
        ISAAC64_SEED1_PREFIX_SHA256
    );
    ks
}

/// Apply WeChat's live-measured server encryption to a slice `[start..=end]`:
/// - `start >= 128 KiB`: unencrypted (`X-enclen = 0`).
/// - `start < 128 KiB`: XORed from keystream index **0** (`xor_from_0` quirk!),
///   covering `min(len, 128 KiB - start)` bytes (reported in `X-enclen`).
fn simulate_server_range_bytes(
    plain: &[u8],
    ks: &[u8],
    start: usize,
    end: usize,
) -> (Vec<u8>, usize) {
    let mut chunk = plain[start..=end].to_vec();
    if start < CHANNELS_PREFIX_BYTES {
        let enc_len = (CHANNELS_PREFIX_BYTES - start).min(chunk.len());
        for i in 0..enc_len {
            chunk[i] ^= ks[i]; // Server quirk: starts at keystream index 0!
        }
        (chunk, enc_len)
    } else {
        (chunk, 0)
    }
}

fn build_reply_frame(pairs: &[(&str, &[u8])], filedata: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, v) in pairs {
        body.extend_from_slice(&(k.len() as u32).to_be_bytes());
        body.extend_from_slice(k.as_bytes());
        body.extend_from_slice(&(v.len() as u32).to_be_bytes());
        body.extend_from_slice(v);
    }
    if !filedata.is_empty() {
        body.extend_from_slice(&8u32.to_be_bytes());
        body.extend_from_slice(b"filedata");
        body.extend_from_slice(&(filedata.len() as u32).to_be_bytes());
        body.extend_from_slice(filedata);
    }
    let body_len = body.len() as u32;
    let mut frame = vec![0xab];
    frame.extend_from_slice(&(body_len + 25).to_be_bytes());
    frame.extend_from_slice(&10005u16.to_be_bytes());
    frame.extend_from_slice(&[0u8; 14]);
    frame.extend_from_slice(&body_len.to_be_bytes());
    frame.extend_from_slice(&body);
    frame
}

fn parse_request_frame(frame: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(frame[0], 0xab);
    let body_len = u32::from_be_bytes(frame[21..25].try_into().unwrap()) as usize;
    assert_eq!(frame.len(), 25 + body_len);
    let mut rest = &frame[25..];
    let mut out = Vec::new();
    while !rest.is_empty() {
        let kl = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let k = String::from_utf8(rest[4..4 + kl].to_vec()).unwrap();
        let vl = u32::from_be_bytes(rest[4 + kl..8 + kl].try_into().unwrap()) as usize;
        let v = rest[8 + kl..8 + kl + vl].to_vec();
        out.push((k, v));
        rest = &rest[8 + kl + vl..];
    }
    out
}

fn field_bytes<'a>(fields: &'a [(String, Vec<u8>)], key: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_slice())
}

fn test_routes() -> SnsCdnRoutes {
    let config = CdnConfig {
        version: 1,
        uin: u64::from(TEST_UIN),
        auth_key: b"sns-auth-key".to_vec(),
        client_version: 0x04010d1a,
        client_os_type: "linux".into(),
        server_ips: vec![Ipv4Addr::new(93, 184, 216, 34)],
        location: None,
        front_id: 0,
    };
    let mk = || SnsCdnRoute {
        config: config.clone(),
        ports: vec![443],
        rule: crate::media::cdn_rules::RouteQuery {
            biz: 3,
            app: 102,
            file_type: 20202,
            op: 2,
        },
        source: super::route::RouteSource::AppDnsInfo,
        tls: true,
        quic: false,
    };
    SnsCdnRoutes {
        photo: mk(),
        video: mk(),
        video_download: Some(mk()),
        thumb_download: None,
    }
}

struct FixedClock;
impl Clock for FixedClock {
    fn unix_time_secs(&self) -> Result<u32> {
        Ok(1_700_000_000)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_000)
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _duration: Duration) -> TransportFuture<'_, ()> {
        Box::pin(async {})
    }
}

type FieldList = Vec<(String, Vec<u8>)>;
type CdnAnswerFn = Box<dyn Fn(&[(String, Vec<u8>)]) -> Vec<u8> + Send + Sync>;

struct FakeSnsCdn {
    answer: CdnAnswerFn,
    seen: Mutex<Vec<FieldList>>,
}

struct FakeConn {
    cdn: Arc<FakeSnsCdn>,
    buf: Vec<u8>,
    reply: Vec<u8>,
}

impl AsyncByteStream for FakeConn {
    fn read<'a>(
        &'a mut self,
        out: &'a mut [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<ReadOutcome>> {
        let outcome = if self.reply.is_empty() {
            ReadOutcome::Eof
        } else {
            let n = out.len().min(self.reply.len());
            out[..n].copy_from_slice(&self.reply[..n]);
            self.reply.drain(..n);
            ReadOutcome::Bytes(n)
        };
        Box::pin(async move { Ok(outcome) })
    }

    fn write_all<'a>(
        &'a mut self,
        data: &'a [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<()>> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= 25 {
            let total = u32::from_be_bytes(self.buf[1..5].try_into().unwrap()) as usize;
            if self.buf.len() >= total {
                let frame: Vec<u8> = self.buf.drain(..total).collect();
                let fields = parse_request_frame(&frame);
                self.cdn.seen.lock().unwrap().push(fields.clone());
                let resp = (self.cdn.answer)(&fields);
                self.reply.extend_from_slice(&resp);
            }
        }
        Box::pin(async { Ok(()) })
    }

    fn close(&mut self) -> TransportFuture<'_, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

struct FakeSnsStreams(Arc<FakeSnsCdn>);
impl StreamTransport for FakeSnsStreams {
    fn connect<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async { anyhow::bail!("plain TCP must not be used for Moments cmd=10005") })
    }

    fn connect_tls<'a>(
        &'a self,
        _host: &'a str,
        port: u16,
        server_name: &'a str,
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        assert_eq!(port, 443);
        assert_eq!(server_name, "wxapp.tc.qq.com");
        let conn: Box<dyn AsyncByteStream> = Box::new(FakeConn {
            cdn: self.0.clone(),
            buf: Vec::new(),
            reply: Vec::new(),
        });
        Box::pin(async move { Ok(conn) })
    }
}

struct FnHttp(Box<dyn Fn(HttpRequest) -> Result<HttpResponse> + Send + Sync>);
impl HttpTransport for FnHttp {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_, Result<HttpResponse>> {
        let res = (self.0)(request);
        Box::pin(async move { res })
    }
}

#[tokio::test]
async fn cmd10005_prefix_cache_avoids_xor_from_0_quirk_and_seeks_to_eof_moov_with_pinned_ticket() {
    let plain = synthetic_nonfaststart_mp4();
    let ks = reference_seed1_keystream();
    let plain_srv = plain.clone();
    let ks_srv = ks.clone();

    let cdn = Arc::new(FakeSnsCdn {
        seen: Mutex::new(Vec::new()),
        answer: Box::new(move |fields| {
            let seq = field_bytes(fields, "seq").unwrap();
            let start: usize = std::str::from_utf8(field_bytes(fields, "rangestart").unwrap())
                .unwrap()
                .parse()
                .unwrap();
            let req_end: usize = std::str::from_utf8(field_bytes(fields, "rangeend").unwrap())
                .unwrap()
                .parse()
                .unwrap();
            let end = req_end.min(plain_srv.len() - 1);
            let (chunk, enc_len) = simulate_server_range_bytes(&plain_srv, &ks_srv, start, end);
            let total_s = plain_srv.len().to_string();
            let start_s = start.to_string();
            let end_s = end.to_string();
            let enclen_s = enc_len.to_string();
            build_reply_frame(
                &[
                    ("retcode", b"0"),
                    ("seq", seq),
                    ("rangestart", start_s.as_bytes()),
                    ("rangeend", end_s.as_bytes()),
                    ("totalsize", total_s.as_bytes()),
                    ("X-encflag", b"1"),
                    ("X-enclen", enclen_s.as_bytes()),
                    ("X-snsvideoflag", b"xV1"),
                    ("X-snsvideoticket", b"synthetic-ticket-1"),
                    ("videoformat", b"1"),
                ],
                &chunk,
            )
        }),
    });
    let streams = FakeSnsStreams(cdn.clone());
    let unused_http = FnHttp(Box::new(|_| anyhow::bail!("unexpected HTTPS call")));
    let routes = test_routes();
    let source = SnsMediaSource {
        kind: SnsMediaKind::Video,
        url: TEST_SNS_URL.into(),
        key: 0,
        enc_idx: 0,
        token: String::new(),
        enc_key: Some(1),
        md5: None,
    };

    let probe = probe_sns_video_range_cdn(&routes, &source, &streams, &unused_http, &FixedClock)
        .await
        .unwrap();
    assert_eq!(probe.total_bytes, plain.len() as u64);
    assert!(probe.prefix_encrypted);
    assert_eq!(probe.prefix_plain.len(), CHANNELS_PREFIX_BYTES);
    assert_eq!(&probe.prefix_plain[4..8], b"ftyp");
    assert_eq!(cdn.seen.lock().unwrap().len(), 1);

    // Non-zero in-prefix ranges are served from cached decrypted prefix (0 extra requests,
    // completely immune to the simulated xor_from_0 server quirk!).
    for (start, end) in [(8u64, 63u64), (64, 1087), (0, 1)] {
        let mut out = Vec::new();
        stream_sns_video_range_cdn(
            &routes,
            &source,
            &probe,
            start,
            end,
            &streams,
            &unused_http,
            &FixedClock,
            &mut out,
        )
        .await
        .unwrap();
        assert_eq!(out, &plain[start as usize..=end as usize]);
    }
    assert_eq!(cdn.seen.lock().unwrap().len(), 1);

    // Straddling the 128 KiB boundary joins cached prefix + unencrypted tail seamlessly.
    let mut straddle = Vec::new();
    stream_sns_video_range_cdn(
        &routes,
        &source,
        &probe,
        130_000,
        140_000,
        &streams,
        &unused_http,
        &FixedClock,
        &mut straddle,
    )
    .await
    .unwrap();
    assert_eq!(straddle, &plain[130_000..=140_000]);

    // Seek straight to EOF moov box: sends pinned X-snsvideoflag + X-snsvideoticket
    // and never reads the middle mdat!
    let mut moov = Vec::new();
    stream_sns_video_range_cdn(
        &routes,
        &source,
        &probe,
        196_608,
        196_639,
        &streams,
        &unused_http,
        &FixedClock,
        &mut moov,
    )
    .await
    .unwrap();
    assert_eq!(moov, &plain[196_608..=196_639]);
    assert_eq!(&moov[4..8], b"moov");

    let seen = cdn.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    let moov_req = &seen[2];
    assert_eq!(
        field_bytes(moov_req, "X-snsvideoflag"),
        Some(b"xV1".as_slice())
    );
    assert_eq!(
        field_bytes(moov_req, "X-snsvideoticket"),
        Some(b"synthetic-ticket-1".as_slice())
    );
    assert_eq!(
        field_bytes(moov_req, "rangestart"),
        Some(b"196608".as_slice())
    );
}

#[tokio::test]
async fn direct_https_moments_range_avoids_xor_from_0_quirk_and_signals_unsupported_on_200() {
    let plain = synthetic_nonfaststart_mp4();
    let ks = reference_seed1_keystream();
    let plain_srv = plain.clone();
    let ks_srv = ks.clone();
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_srv = calls.clone();

    let http = FnHttp(Box::new(move |req| {
        assert_eq!(req.method, HttpMethod::Get);
        let range = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("range"))
            .map(|(_, v)| v.clone())
            .unwrap();
        calls_srv.lock().unwrap().push(range.clone());
        let (s, e) = range
            .strip_prefix("bytes=")
            .unwrap()
            .split_once('-')
            .unwrap();
        let start: usize = s.parse().unwrap();
        let end: usize = e.parse::<usize>().unwrap().min(plain_srv.len() - 1);
        let (chunk, enc_len) = simulate_server_range_bytes(&plain_srv, &ks_srv, start, end);
        Ok(HttpResponse {
            status: 206,
            headers: vec![
                (
                    "content-range".into(),
                    format!("bytes {start}-{end}/{}", plain_srv.len()),
                ),
                ("x-encflag".into(), "1".into()),
                ("x-enclen".into(), enc_len.to_string()),
            ],
            body: chunk,
        })
    }));
    let source = SnsMediaSource {
        kind: SnsMediaKind::Video,
        url: TEST_HTTPS_URL.into(),
        key: 0,
        enc_idx: 0,
        token: String::new(),
        enc_key: Some(1),
        md5: None,
    };

    let probe = probe_sns_video_range_https(&source, &http).await.unwrap();
    assert_eq!(probe.total_bytes, plain.len() as u64);

    // In-prefix non-zero range served from cache (0 extra HTTPS calls).
    let mut in_prefix = Vec::new();
    stream_sns_video_range_https(&source, &probe, 8, 1031, &http, &mut in_prefix)
        .await
        .unwrap();
    assert_eq!(in_prefix, &plain[8..=1031]);
    assert_eq!(calls.lock().unwrap().len(), 1);

    // EOF moov box fetched directly via HTTPS Range.
    let mut moov = Vec::new();
    stream_sns_video_range_https(&source, &probe, 196_608, 196_639, &http, &mut moov)
        .await
        .unwrap();
    assert_eq!(moov, &plain[196_608..=196_639]);
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &["bytes=0-131071", "bytes=196608-196639"]
    );

    // 200 OK ignoring Range on a large object signals RangeUnsupported.
    let http_200 = FnHttp(Box::new(|_| {
        Err(anyhow::Error::new(
            crate::transport::TransportError::ResponseTooLarge,
        ))
    }));
    let err = probe_sns_video_range_https(&source, &http_200)
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_some(),
        "expected RangeUnsupported: {err:#}"
    );
}
