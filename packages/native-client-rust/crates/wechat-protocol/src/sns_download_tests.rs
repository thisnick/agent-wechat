//! Moments video downloads with command 10005 against a scripted CDN. The
//! request field order and values are written by hand from the static
//! analysis of the official Linux 4.1.13.26 downloader (`PackBaseInfo` and
//! `PackSnsDownload`, its reply table and result codes), not produced by this
//! crate's encoder; the replies, addresses and files are synthetic.
use super::super::download::download_reply_frame;
use super::*;
use crate::moments::{SnsMediaKind, SnsMediaReply, SnsMediaSource};

/// A 1×1 PNG, written by hand.
const PNG: &str = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63606060f80f00010401005fe5c34b0000000049454e44ae426082";

/// A video address on an approved host, as post XML gives it.
const VIDEO_URL: &str =
    "http://snsvideo.c2c.wechat.com/102/20202/snsvideodownload?encfilekey=x&token=t&idx=1";

/// The fields of a first video range request, in the official order: base
/// fields (`ver` … `acceptdupack`, with the empty `scene`), the range and task,
/// then the video block. Empty optional fields are left out.
const FIRST_VIDEO_KEYS: [&str; 26] = [
    "ver",
    "weixinnum",
    "province",
    "city",
    "isp",
    "seq",
    "clientversion",
    "clientostype",
    "authkey",
    "nettype",
    "acceptdupack",
    "scene",
    "url",
    "rangestart",
    "rangeend",
    "taskid",
    "lastretcode",
    "ipseq",
    "redirect",
    "redirectfail",
    "redirect_type",
    "lastvideoformat",
    "videoformat",
    "redirectcdntype",
    "is_ztc_access",
    "X-snsvideoflag",
];

fn video_source(url: &str) -> SnsMediaSource {
    SnsMediaSource {
        kind: SnsMediaKind::Video,
        url: url.into(),
        key: 0,
        enc_idx: 0,
        token: String::new(),
        enc_key: Some(9),
        md5: None,
    }
}

/// A plain MP4-like file of `size` bytes.
fn file(size: usize) -> Vec<u8> {
    let mut out = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".to_vec();
    out.extend((0..size.saturating_sub(24)).map(|i| (i % 251) as u8));
    out.truncate(size);
    out
}

/// A command 10005 reply frame, written by hand: magic, total length (big
/// endian), command 0x2715, a zero UIN and reserved bytes, the body length,
/// then the fields with `filedata` last when there is media.
fn video_reply(pairs: &[(&str, &[u8])], data: Option<&[u8]>) -> Vec<u8> {
    let mut body = kv(pairs);
    if let Some(data) = data {
        body.extend(8u32.to_be_bytes());
        body.extend(b"filedata");
        body.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        body.extend(data);
    }
    let len = u32::try_from(body.len()).unwrap();
    let mut out = vec![0xab];
    out.extend((len + 25).to_be_bytes());
    out.extend([0x27, 0x15]);
    out.extend([0u8; 14]);
    out.extend(len.to_be_bytes());
    out.extend(body);
    out
}

/// The fields of one request frame, in order.
fn request_fields(frame: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(frame[0], 0xab);
    assert_eq!(&frame[5..7], &[0x27, 0x15], "command 10005");
    assert_eq!(&frame[7..11], &UIN.to_le_bytes());
    assert_eq!(&frame[11..21], &[0u8; 10]);
    let body_len = u32::from_be_bytes(frame[21..25].try_into().unwrap()) as usize;
    assert_eq!(frame.len(), 25 + body_len);
    let mut rest = &frame[25..];
    let mut out = Vec::new();
    while !rest.is_empty() {
        let klen = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let key = String::from_utf8(rest[4..4 + klen].to_vec()).unwrap();
        let vlen = u32::from_be_bytes(rest[4 + klen..8 + klen].try_into().unwrap()) as usize;
        out.push((key, rest[8 + klen..8 + klen + vlen].to_vec()));
        rest = &rest[8 + klen + vlen..];
    }
    out
}

fn value<'a>(fields: &'a [(String, Vec<u8>)], key: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_slice())
}

fn number(fields: &[(String, Vec<u8>)], key: &str) -> u64 {
    std::str::from_utf8(value(fields, key).unwrap())
        .unwrap()
        .parse()
        .unwrap()
}

/// One request a connection answered: the connection's number and the
/// request's fields.
type Asked = (usize, Vec<(String, Vec<u8>)>);

/// Answers one request: the connection's host and the request's fields.
type Answer = Box<dyn Fn(&str, &[(String, Vec<u8>)]) -> Vec<u8> + Send + Sync>;

/// A CDN that answers each request frame on a connection in turn.
struct VideoCdn {
    answer: Answer,
    /// TLS connections: host, port and SNI.
    tls: Mutex<Vec<(String, u16, String)>>,
    /// Every request: the connection's number and its fields.
    requests: Mutex<Vec<Asked>>,
}

#[derive(Clone)]
struct VideoStreams(Arc<VideoCdn>);

struct VideoConnection {
    cdn: Arc<VideoCdn>,
    number: usize,
    host: String,
    written: Vec<u8>,
    pending: Vec<u8>,
}

impl VideoStreams {
    fn new(answer: impl Fn(&str, &[(String, Vec<u8>)]) -> Vec<u8> + Send + Sync + 'static) -> Self {
        Self(Arc::new(VideoCdn {
            answer: Box::new(answer),
            tls: Mutex::default(),
            requests: Mutex::default(),
        }))
    }
    fn tls(&self) -> Vec<(String, u16, String)> {
        self.0.tls.lock().unwrap().clone()
    }
    fn requests(&self) -> Vec<Asked> {
        self.0.requests.lock().unwrap().clone()
    }
}

impl StreamTransport for VideoStreams {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        panic!("a Moments video download never opens a plain connection");
    }

    fn connect_tls<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        server_name: &'a str,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move {
            let mut tls = self.0.tls.lock().unwrap();
            tls.push((host.to_owned(), port, server_name.to_owned()));
            Ok(Box::new(VideoConnection {
                cdn: self.0.clone(),
                number: tls.len(),
                host: host.to_owned(),
                written: vec![],
                pending: vec![],
            }) as Box<dyn AsyncByteStream>)
        })
    }
}

impl AsyncByteStream for VideoConnection {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<ReadOutcome>> {
        Box::pin(async move {
            if self.pending.is_empty() && self.written.len() >= 25 {
                let total = u32::from_be_bytes(self.written[1..5].try_into().unwrap()) as usize;
                if self.written.len() >= total {
                    let frame: Vec<u8> = self.written.drain(..total).collect();
                    let fields = request_fields(&frame);
                    self.pending = (self.cdn.answer)(&self.host, &fields);
                    self.cdn
                        .requests
                        .lock()
                        .unwrap()
                        .push((self.number, fields));
                }
            }
            if self.pending.is_empty() {
                return Ok(ReadOutcome::Eof);
            }
            let n = self.pending.len().min(buf.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(ReadOutcome::Bytes(n))
        })
    }
    fn write_all<'a>(
        &'a mut self,
        buf: &'a [u8],
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            self.written.extend_from_slice(buf);
            Ok(())
        })
    }
    fn close<'a>(&'a mut self) -> crate::transport::TransportFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// An HTTP transport that must not be used.
struct NoHttp;
impl crate::transport::HttpTransport for NoHttp {
    fn send<'a>(
        &'a self,
        _: crate::transport::HttpRequest,
    ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
        panic!("no HTTP request expected");
    }
}

/// A clock whose waits return at once and are recorded.
#[derive(Default)]
struct Waits(Mutex<Vec<Duration>>);
impl crate::transport::Clock for Waits {
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_000)
    }
    fn sleep<'a>(&'a self, duration: Duration) -> crate::transport::TransportFuture<'a, ()> {
        self.0.lock().unwrap().push(duration);
        Box::pin(std::future::ready(()))
    }
}

/// Serve `content` in the ranges asked for, with these extra reply fields.
fn serving(content: Vec<u8>, extra: Vec<(&'static str, Vec<u8>)>) -> VideoStreams {
    VideoStreams::new(move |_, fields| {
        let start = number(fields, "rangestart") as usize;
        let end = (number(fields, "rangeend") as usize).min(content.len() - 1);
        let (seq, from, to, total) = (
            value(fields, "seq").unwrap().to_vec(),
            start.to_string(),
            end.to_string(),
            content.len().to_string(),
        );
        let mut pairs: Vec<(&str, &[u8])> = vec![
            ("seq", &seq),
            ("retcode", b"0"),
            ("totalsize", total.as_bytes()),
            ("rangestart", from.as_bytes()),
            ("rangeend", to.as_bytes()),
        ];
        pairs.extend(extra.iter().map(|(k, v)| (*k, v.as_slice())));
        video_reply(&pairs, Some(&content[start..=end]))
    })
}

fn download(
    streams: &VideoStreams,
    source: &SnsMediaSource,
    target: SnsDownloadTarget,
) -> Result<(SnsMediaReply, SnsCdnDownloadNotes)> {
    block_on(download_sns_video_cdn(
        &routes(),
        source,
        target,
        streams,
        &NoHttp,
        &Waits::default(),
    ))
}

#[test]
fn the_approved_video_hosts_are_the_official_list_compared_exactly() {
    assert_eq!(SNS_APPROVED_VIDEO_HOSTS.len(), 36);
    assert_eq!(SNS_APPROVED_VIDEO_HOSTS[0], "weixinf.tc.qq.com");
    assert_eq!(SNS_APPROVED_VIDEO_HOSTS[33], "snsvideo.c2c.wechat.com");
    assert_eq!(SNS_APPROVED_VIDEO_HOSTS[35], "vweixinf.tc.qq.com");
    let routes = routes();
    let carrier =
        |url: &str| sns_download_carrier(&routes, &video_source(url), SnsDownloadTarget::Video);
    assert_eq!(carrier(VIDEO_URL), SnsDownloadCarrier::Cdn);
    // No suffix, wildcard or case folding, as the official client compares.
    for url in [
        "http://SNSVIDEO.c2c.wechat.com/v",
        "http://x.snsvideo.c2c.wechat.com/v",
        "http://mmsns.qpic.cn/v",
    ] {
        assert_eq!(carrier(url), SnsDownloadCarrier::Host, "{url}");
    }
}

#[test]
fn a_single_range_video_is_one_request_in_the_official_field_order() {
    let content = file(1000);
    let streams = serving(content.clone(), vec![]);
    let (reply, notes) =
        download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    assert_eq!(notes, SnsCdnDownloadNotes::default());
    // The route's address over TLS on 443 with the download SNI, never the
    // address's own host.
    assert_eq!(
        streams.tls(),
        [("9.9.9.9".into(), 443, "wxapp.tc.qq.com".into())]
    );
    let [(_, fields)] = streams.requests().try_into().unwrap();
    assert_eq!(
        fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        FIRST_VIDEO_KEYS
    );
    for (key, expected) in [
        ("ver", "1"),
        ("weixinnum", "168496141"),
        ("authkey", "sns"),
        ("nettype", "1"),
        ("acceptdupack", "1"),
        ("scene", ""),
        // The feed address unchanged: still http://, idx and token as given.
        ("url", VIDEO_URL),
        ("rangestart", "0"),
        ("rangeend", "262143"),
        ("lastretcode", "0"),
        ("ipseq", "0"),
        ("redirect", "1"),
        ("redirectfail", "0"),
        ("redirect_type", "1"),
        ("lastvideoformat", "1"),
        ("videoformat", "1"),
        ("redirectcdntype", "3"),
        ("is_ztc_access", "0"),
        ("X-snsvideoflag", "V1"),
    ] {
        assert_eq!(value(&fields, key), Some(expected.as_bytes()), "{key}");
    }
}

#[test]
fn a_reply_frame_is_read_from_hand_written_bytes() {
    // ab | total 0x48 | 2715 | uin and reserved (14 zero bytes) | body 0x2f |
    // seq "7" | retcode "0" | filedata "abc".
    let raw = hex::decode(concat!(
        "ab",
        "00000048",
        "2715",
        "0000000000000000000000000000",
        "0000002f",
        "00000003",
        "736571",
        "00000001",
        "37",
        "00000007",
        "726574636f6465",
        "00000001",
        "30",
        "00000008",
        "66696c6564617461",
        "00000003",
        "616263",
    ))
    .unwrap();
    let (used, fields, data) = download_reply_frame(&raw).unwrap().unwrap();
    assert_eq!(used, raw.len());
    assert_eq!(fields.get("seq").map(Vec::as_slice), Some(&b"7"[..]));
    assert_eq!(data, b"abc");
    // Cut short, it waits for more; with a field after filedata, it is refused.
    assert!(download_reply_frame(&raw[..raw.len() - 1])
        .unwrap()
        .is_none());
    let mut after = video_reply(&[("seq", b"7")], Some(b"abc"));
    let extra = kv(&[("retcode", b"0")]);
    after.extend(&extra);
    let total = u32::from_be_bytes(after[1..5].try_into().unwrap()) + extra.len() as u32;
    after[1..5].copy_from_slice(&total.to_be_bytes());
    after[21..25].copy_from_slice(&(total - 25).to_be_bytes());
    assert!(download_reply_frame(&after).is_err());
    // The command is kept, not compared, as the official reader does.
    let mut other = raw.clone();
    other[5..7].copy_from_slice(&[0x27, 0x12]);
    assert!(download_reply_frame(&other).unwrap().is_some());
}

#[test]
fn a_reply_that_is_no_frame_is_described_by_its_first_bytes() {
    let streams =
        VideoStreams::new(|_, _| b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n".to_vec());
    let error = download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video)
        .err()
        .unwrap();
    let reason = format!("{error:#}");
    assert!(reason.contains("no 0xAB frame"), "{reason}");
    assert!(
        reason.contains("reply bytes read, first 32: 485454502f312e31"),
        "{reason}"
    );
    assert!(
        reason.contains("(text \"HTTP/1.1 400 Bad Request"),
        "{reason}"
    );
}

#[test]
fn a_long_video_comes_in_256_kib_ranges_on_one_connection_replaying_the_ticket() {
    let content = file(600_000);
    let streams = serving(
        content.clone(),
        vec![
            ("X-snsvideoticket", b"ticket-1".to_vec()),
            ("X-snsvideoflag", b"V2".to_vec()),
        ],
    );
    let (reply, _) =
        download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    assert_eq!(streams.tls().len(), 1, "one connection");
    let requests = streams.requests();
    let ranges: Vec<(u64, u64)> = requests
        .iter()
        .map(|(_, f)| (number(f, "rangestart"), number(f, "rangeend")))
        .collect();
    assert_eq!(
        ranges,
        [(0, 262_143), (262_144, 524_287), (524_288, 599_999)]
    );
    let (_, first) = &requests[0];
    assert_eq!(value(first, "X-snsvideoticket"), None);
    assert_eq!(value(first, "X-snsvideoflag"), Some(&b"V1"[..]));
    for (_, later) in &requests[1..] {
        assert_eq!(value(later, "X-snsvideoticket"), Some(&b"ticket-1"[..]));
        assert_eq!(value(later, "X-snsvideoflag"), Some(&b"V2"[..]));
        assert_eq!(value(later, "is_ztc_access"), None);
        assert_eq!(value(later, "redirectcdntype"), Some(&b"3"[..]));
    }
}

#[test]
fn an_encrypted_prefix_is_removed_with_the_post_key() {
    let content = file(300_000);
    let mut sent = content.clone();
    wechat_media::isaac64::Isaac64Keystream::new(9).apply(&mut sent[..1024]);
    let streams = serving(
        sent,
        vec![("X-encflag", b"1".to_vec()), ("X-enclen", b"1024".to_vec())],
    );
    let (reply, _) =
        download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
}

#[test]
fn a_private_redirect_moves_to_its_addresses_over_tls() {
    let content = file(1000);
    let served = serving(content.clone(), vec![]);
    let streams = VideoStreams::new(move |host, fields| {
        if host == "9.9.9.9" {
            let seq = value(fields, "seq").unwrap().to_vec();
            return video_reply(
                &[
                    ("seq", &seq),
                    ("retcode", b"-5103302"),
                    ("redirect_proto", b"PRIVATE"),
                    ("redirect_ip1", b"1.2.3.4"),
                ],
                None,
            );
        }
        (served.0.answer)(host, fields)
    });
    let (reply, notes) =
        download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    assert_eq!(notes.private_redirects, 1);
    assert_eq!(
        streams.tls(),
        [
            ("9.9.9.9".into(), 443, "wxapp.tc.qq.com".into()),
            ("1.2.3.4".into(), 443, "wxapp.tc.qq.com".into()),
        ]
    );
    let requests = streams.requests();
    let (_, after) = &requests[1];
    // A redirect's address is no route slot; the redirect is reported.
    assert_eq!(value(after, "ipseq"), None);
    assert_eq!(value(after, "redirect_type"), Some(&b"0"[..]));
    assert_eq!(value(after, "lastretcode"), Some(&b"-5103302"[..]));
}

#[test]
fn an_http_redirect_is_refused_and_the_download_goes_on() {
    let content = file(1000);
    let served = serving(content.clone(), vec![]);
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let streams = VideoStreams::new(move |host, fields| {
        let mut asked = count.lock().unwrap();
        *asked += 1;
        if *asked == 1 {
            let seq = value(fields, "seq").unwrap().to_vec();
            return video_reply(
                &[
                    ("seq", &seq),
                    ("retcode", b"0"),
                    (
                        "redirectcdnurl",
                        b"http://vweixinf.tc.qq.com/redirected?x=1",
                    ),
                ],
                None,
            );
        }
        (served.0.answer)(host, fields)
    });
    // NoHttp: an http:// address is never fetched.
    let (reply, notes) =
        download(&streams, &video_source(VIDEO_URL), SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    assert_eq!(notes.refused_redirects, ["vweixinf.tc.qq.com"]);
    let requests = streams.requests();
    let (_, again) = &requests[1];
    assert_eq!(value(again, "redirectfail"), Some(&b"1"[..]));
    assert_eq!(value(again, "redirectcdntype"), None);
    assert_eq!(value(again, "redirect_type"), Some(&b"0"[..]));
}

#[test]
fn a_route_without_tls_or_a_host_not_on_the_list_is_not_downloaded_here() {
    let account = state();
    // A download rule (business 3, app 102, file type 20202, operation 2) to
    // an entry without TLS flags.
    let rules = table(
        UIN,
        &[rule([4, 3, 102, 20202, 2, 1])],
        &[entry(1, [5, 5, 5, 5], 80, b"rule")],
    );
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&rules))]);
    let routes = decode_sns_cdn_routes(&input, &account).unwrap();
    let source = video_source(VIDEO_URL);
    assert_eq!(
        sns_download_carrier(&routes, &source, SnsDownloadTarget::Video),
        SnsDownloadCarrier::CdnWithoutTls
    );
    let streams = serving(file(10), vec![]);
    let refused = block_on(download_sns_video_cdn(
        &routes,
        &source,
        SnsDownloadTarget::Video,
        &streams,
        &NoHttp,
        &Waits::default(),
    ));
    assert!(refused.is_err());
    let elsewhere = video_source("http://mmsns.qpic.cn/v");
    let refused = download(&streams, &elsewhere, SnsDownloadTarget::Video);
    assert!(refused.is_err());
    assert!(streams.tls().is_empty(), "nothing is sent");
}

/// Reply with `retcode` until `times` requests were answered, then serve.
fn refusing(code: &'static [u8], times: usize, content: Vec<u8>) -> VideoStreams {
    let served = serving(content, vec![]);
    let asked = Arc::new(Mutex::new(0));
    VideoStreams::new(move |host, fields| {
        let mut asked = asked.lock().unwrap();
        *asked += 1;
        if *asked <= times {
            let seq = value(fields, "seq").unwrap().to_vec();
            return video_reply(&[("seq", &seq), ("retcode", code)], None);
        }
        (served.0.answer)(host, fields)
    })
}

#[test]
fn retries_refusals_and_stale_routes_follow_the_official_codes() {
    let content = file(1000);
    let source = video_source(VIDEO_URL);
    // A listed code is sent again, at most twice.
    let streams = refusing(b"-5103100", 2, content.clone());
    let (reply, notes) = download(&streams, &source, SnsDownloadTarget::Video).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    assert_eq!(notes.retries, 2);
    let (_, retried) = &streams.requests()[1];
    assert_eq!(value(retried, "lastretcode"), Some(&b"-5103100"[..]));
    // Sent again on a new connection, reporting the attempt.
    assert_eq!(value(retried, "retrycnt"), Some(&b"1"[..]));
    assert_eq!(value(retried, "lastip"), Some(&b"9.9.9.9"[..]));
    assert_eq!(streams.tls().len(), 3);
    let error = download(
        &refusing(b"-5103100", 3, content.clone()),
        &source,
        SnsDownloadTarget::Video,
    )
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "moments_media_download_failed");
    let rejected = error.downcast_ref::<crate::ServiceRejected>().unwrap();
    assert_eq!(rejected.code, -5_103_100);
    // Any other code fails at once, carrying it.
    let streams = refusing(b"-5103400", 1, content.clone());
    let error = download(&streams, &source, SnsDownloadTarget::Video)
        .err()
        .unwrap();
    assert_eq!(
        error.downcast_ref::<crate::ServiceRejected>().unwrap().code,
        -5_103_400
    );
    assert_eq!(streams.requests().len(), 1);
    // A stale route asks the caller to read the routes again.
    let error = download(
        &refusing(b"-5103011", 1, content),
        &source,
        SnsDownloadTarget::Video,
    )
    .err()
    .unwrap();
    assert!(error.downcast_ref::<SnsRouteStale>().is_some());
}

#[test]
fn a_video_thumbnail_request_has_no_video_fields() {
    let content = hex::decode(PNG).unwrap();
    let streams = serving(content.clone(), vec![]);
    let mut source = video_source("http://szzjwxsns.video.qq.com/102/20250/snsvideodownload?m=x");
    source.kind = SnsMediaKind::Image;
    source.enc_key = None;
    let (reply, _) = download(&streams, &source, SnsDownloadTarget::VideoThumb).unwrap();
    assert_eq!(reply.into_plain().unwrap(), content);
    let [(_, fields)] = streams.requests().try_into().unwrap();
    for key in ["redirect", "videoformat", "X-snsvideoflag", "is_ztc_access"] {
        assert_eq!(value(&fields, key), None, "{key}");
    }
    assert_eq!(value(&fields, "rangestart"), Some(&b"0"[..]));
}

/// A transport whose TLS handshakes find a certificate for other names.
struct WrongName;
impl StreamTransport for WrongName {
    fn connect<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        panic!("a Moments video download never opens a plain connection");
    }

    fn connect_tls<'a>(
        &'a self,
        _: &'a str,
        _: u16,
        _: &'a str,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async {
            Err(anyhow::Error::new(TransportError::Disconnected)
                .context(crate::transport::CertificateNameMismatch {
                    host: "wxapp.tc.qq.com".into(),
                    presented: vec!["*.example.net".into()],
                })
                .context("TLS certificate not verified"))
        })
    }
}

#[test]
fn a_certificate_for_other_names_on_the_cdn_has_its_own_code() {
    let error = block_on(download_sns_video_cdn(
        &routes(),
        &video_source(VIDEO_URL),
        SnsDownloadTarget::Video,
        &WrongName,
        &NoHttp,
        &Waits::default(),
    ))
    .err()
    .unwrap();
    assert_eq!(error.to_string(), "moments_media_certificate_mismatch");
    assert!(format!("{error:#}").contains("valid only for *.example.net"));
}
