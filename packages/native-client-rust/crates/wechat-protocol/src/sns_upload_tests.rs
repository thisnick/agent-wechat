//! Moments uploads against a scripted CDN on a fake stream transport. The
//! expected bytes and field orders are written by hand from the static
//! analysis of the official Linux 4.1.13.26 uploader (frame header layout,
//! packer order, multiphase schemas), not produced by this crate's encoder;
//! the CDN replies and addresses are synthetic.
use super::*;
use crate::media::tests::block_on;
use crate::protobuf as p;
use crate::transport::{AsyncByteStream, ReadOutcome, StreamTransport, TransportError};
use std::sync::{Arc, Mutex};

const UIN: u32 = 0x0a0b_0c0d;

#[path = "sns_download_tests.rs"]
mod download;

/// An independent field encoder for expected bodies: big-endian lengths.
fn kv(pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in pairs {
        out.extend(u32::try_from(key.len()).unwrap().to_be_bytes());
        out.extend(key.as_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_be_bytes());
        out.extend(*value);
    }
    out
}

fn state() -> AccountState {
    AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: UIN,
        own_username: "wxid_example".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![2; 24],
        response_key: vec![3; 24],
        auto_auth_key: vec![4; 16],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: crate::AuthSnapshot::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    }
}

/// A `CDNDnsInfo` group (1 Ver, 2 Uin, 6 address {1 IP}, 8 AuthKey buffer).
fn group(ip: &str, auth: &[u8]) -> Vec<u8> {
    [
        p::uint(1, 1),
        p::uint(2, u64::from(UIN)),
        p::bytes(6, &p::bytes(1, ip.as_bytes())),
        p::bytes(8, &p::buffer(auth)),
    ]
    .concat()
}

/// A routing rule (1 sequence, 2 business, 3 app, 4 file type, 5 operation,
/// 6 entry ID) and an entry (1 ID, 2 front ID, 3 IP as little-endian u32,
/// 7 port, 8 raw auth key).
fn rule(values: [u32; 6]) -> Vec<u8> {
    values
        .iter()
        .enumerate()
        .flat_map(|(i, v)| p::uint(i as u32 + 1, u64::from(*v)))
        .collect()
}
fn entry(id: u32, ip: [u8; 4], port: u32, auth: &[u8]) -> Vec<u8> {
    [
        p::uint(1, u64::from(id)),
        p::uint(2, 500 + u64::from(id)),
        p::int32(3, u32::from_le_bytes(ip) as i32),
        p::uint(7, u64::from(port)),
        p::bytes(8, auth),
    ]
    .concat()
}
fn table(uin: u32, rules: &[Vec<u8>], entries: &[Vec<u8>]) -> Vec<u8> {
    [
        p::uint(1, 1),
        p::uint(2, u64::from(uin)),
        p::uint(3, 11),
        p::uint(4, 22),
        p::uint(5, 33),
        entries.iter().flat_map(|e| p::bytes(7, e)).collect(),
        rules.iter().flat_map(|r| p::bytes(8, r)).collect(),
    ]
    .concat()
}

/// A `getcdndns` reply with these optional fields after the chat group.
fn bootstrap(extra: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = [
        p::bytes(1, &p::uint(1, 0)),
        p::bytes(2, &group("8.8.8.8", b"chat")),
    ]
    .concat();
    for (number, value) in extra {
        out.extend(p::bytes(*number, value));
    }
    out
}

fn routes() -> SnsCdnRoutes {
    decode_sns_cdn_routes(&bootstrap(&[(3, group("9.9.9.9", b"sns"))]), &state()).unwrap()
}

#[test]
fn the_frame_header_is_laid_out_as_the_official_client_writes_it() {
    // Magic, total length (BE), command 10002 (BE), UIN (LE), ten zero bytes,
    // body length (BE).
    let expected = hex::decode(concat!(
        "ab",
        "0000124d",
        "2712",
        "0d0c0b0a",
        "00000000000000000000",
        "00001234"
    ))
    .unwrap();
    assert_eq!(wire::frame_header(0x1234, UIN).unwrap().to_vec(), expected);
}

#[test]
fn a_photo_frame_keeps_empty_fields_and_ends_with_filedata() {
    let fields = vec![
        ("ver".to_owned(), b"1".to_vec()),
        ("touser".to_owned(), vec![]),
    ];
    let expected = hex::decode(concat!(
        "ab",
        "00000046",             // 70 bytes in all
        "2712",                 // command 10002
        "07000000",             // UIN 7, little-endian
        "00000000000000000000", // reserved
        "0000002d",             // 45 bytes after the header
        "00000003766572",       // "ver"
        "0000000131",           // "1"
        "00000006746f75736572",
        "00000000", // "touser" ""
        "0000000866696c6564617461",
        "00000003", // "filedata", 3 bytes follow
    ))
    .unwrap();
    assert_eq!(wire::photo_frame_head(&fields, 3, 7).unwrap(), expected);
}

#[test]
fn the_file_checksum_is_a_zero_seeded_adler32() {
    // s1 = 97, 195, 294; s2 = 97, 292, 586: (586 << 16) | 294.
    assert_eq!(adler32_zero(b"abc"), 0x024a_0126);
    assert_eq!(adler32_zero(b""), 0);
}

#[test]
fn multiphase_bodies_follow_the_official_schemas() {
    let route = routes().video;
    let step = Step::Block {
        upinfo: b"UP",
        offset: 1_048_576,
        block: b"xyz",
    };
    let body = wire::multiphase_body(&multiphase_fields(&route, 9, 77, "vk", 0, &step));
    let common: [(&str, &[u8]); 27] = [
        ("ver", b"1"),
        ("seq", b"9"),
        ("weixinnum", b"168496141"),
        ("authkey", b"sns"),
        ("nettype", b"1"),
        ("clientversion", b"4067695898"),
        ("clientostype", b"UnifiedPCLinux x86_64"),
        ("taskid", b"77"),
        ("filekey", b"vk"),
        ("from", b"8"),
        ("bizid", b"3"),
        ("appid", b"0"),
        ("filetype", b"20202"),
        ("optype", b"0"),
        ("expectbizid", b"3"),
        ("expectappid", b"102"),
        ("expectfiletype", b"20202"),
        ("expectoptype", b"1"),
        ("frontid", b"0"),
        ("waitsec", b"0"),
        ("retrycnt", b"0"),
        ("lastretcode", b"0"),
        ("ipseq", b"0"),
        ("cli-quic-flag", b"0"),
        ("province", b"0"),
        ("city", b"0"),
        ("isp", b"0"),
    ];
    let common = common.to_vec();
    let block_md5 = hex::encode(crate::crypto::md5(b"xyz"));
    let mut expected = common.clone();
    let block_fields: [(&str, &[u8]); 7] = [
        ("upinfo", b"UP"),
        ("blockmd5", block_md5.as_bytes()),
        ("apptype", b"102"),
        ("weixinnum", b"168496141"),
        ("type", b"20202"),
        ("rangestart", b"1048576"),
        ("blockdata", b"xyz"),
    ];
    expected.extend(block_fields);
    assert_eq!(body, kv(&expected));
    // The first fields, byte for byte: "ver" "1", "seq" "9".
    let first = hex::decode(concat!(
        "00000003766572",
        "0000000131",
        "00000003736571",
        "0000000139"
    ))
    .unwrap();
    assert!(body.starts_with(&first));

    let apply = Step::Apply {
        total: 3,
        cover: b"JPG",
        md5: "abcd",
    };
    let body = wire::multiphase_body(&multiphase_fields(&route, 9, 77, "vk", 0, &apply));
    let mut expected = common.clone();
    let apply_fields: [(&str, &[u8]); 8] = [
        ("apptype", b"102"),
        ("blocksize", b"1048576"),
        ("rawsize", b"3"),
        ("rawthumbsize", b"3"),
        ("hasthumb", b"1"),
        ("thumbdata", b"JPG"),
        ("filekey", b"vk"),
        ("filemd5", b"abcd"),
    ];
    expected.extend(apply_fields);
    assert_eq!(body, kv(&expected));

    let etags = vec![b"e0".to_vec(), b"e1".to_vec()];
    let fin = Step::Fin {
        upinfo: b"UP",
        etags: &etags,
    };
    let body = wire::multiphase_body(&multiphase_fields(&route, 9, 77, "vk", 0, &fin));
    let mut expected = common;
    let fin_fields: [(&str, &[u8]); 4] = [
        ("upinfo", b"UP"),
        ("apptype", b"102"),
        ("etag_0", b"e0"),
        ("etag_1", b"e1"),
    ];
    expected.extend(fin_fields);
    assert_eq!(body, kv(&expected));
}

#[test]
fn a_step_request_carries_the_official_headers() {
    let request = wire::http_request("/sns/fin", std::net::Ipv4Addr::new(9, 9, 9, 9), 42, b"KV");
    assert_eq!(
        String::from_utf8(request).unwrap(),
        "POST /sns/fin HTTP/1.1\r\nAccept: */*\r\nContent-Type: application/octet-stream\r\n\
         Host: 9.9.9.9\r\nUser-Agent: MicroMessenger Client\r\nContent-Length: 2\r\nC-Seq: 42\r\n\r\nKV"
    );
}

#[test]
fn replies_are_read_from_frames_and_http_bodies() {
    let body = kv(&[("Ver", b"1"), ("seq", b"5"), ("retcode", b"0")]);
    let mut frame = wire::frame_header(u32::try_from(body.len()).unwrap(), 0)
        .unwrap()
        .to_vec();
    frame.extend(&body);
    assert!(wire::reply_frame(&frame[..30]).unwrap().is_none());
    let (used, fields) = wire::reply_frame(&frame).unwrap().unwrap();
    assert_eq!((used, fields["ver"].as_slice()), (frame.len(), &b"1"[..]));
    let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    chunked.extend(format!("{:x}\r\n", body.len()).as_bytes());
    chunked.extend(&body);
    chunked.extend(b"\r\n0\r\n\r\n");
    let (status, read) = wire::http_response(&chunked, false).unwrap().unwrap();
    assert_eq!((status, read), (200, body.clone()));
    let short = b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n";
    assert_eq!(
        wire::http_response(short, false).unwrap(),
        Some((400, vec![]))
    );
    assert!(
        wire::http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nab", false)
            .unwrap()
            .is_none()
    );
    assert!(wire::http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nab", true).is_err());
    // A chunk size at the integer limit is refused, not added up.
    let huge =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\nffffffffffffffff\r\n";
    let error = wire::http_response(huge, false).unwrap_err();
    assert_eq!(error.to_string(), "Moments upload reply too large");
    // A reply for another request is a mismatch, even when it refuses.
    let other = kv(&[("ver", b"1"), ("seq", b"6"), ("retcode", b"-1")]);
    let error = link::check_reply(&wire::reply_fields(&other).unwrap(), 5).unwrap_err();
    assert!(ServiceRejected::find(&error).is_none());
}

#[test]
fn routes_take_a_matching_rule_then_app_dns_then_sns_dns_never_the_chat_group() {
    let account = state();
    // Only the chat group: no route.
    assert!(decode_sns_cdn_routes(&bootstrap(&[]), &account).is_err());
    // SnsDnsInfo alone: its built-in rule (business 3, wildcards).
    let sns = routes();
    // The logged form names each route's source and addresses, no credentials.
    assert_eq!(
        format!("{sns:?}"),
        "photo: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0; \
         video: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0; \
         video download: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0; \
         thumbnail download: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0"
    );
    assert_eq!(
        sns.photo.config.server_ips,
        [std::net::Ipv4Addr::new(9, 9, 9, 9)]
    );
    assert_eq!(
        (
            sns.photo.ports.as_slice(),
            sns.photo.rule.biz,
            sns.photo.rule.app
        ),
        (&[443, 80][..], 3, 0)
    );
    // AppDnsInfo sorts before SnsDnsInfo.
    let both = bootstrap(&[(3, group("9.9.9.9", b"sns")), (4, group("4.4.4.4", b"app"))]);
    let app = decode_sns_cdn_routes(&both, &account).unwrap();
    assert_eq!(app.video.config.auth_key, b"app");
    // A rule for the photo's app and file type wins for photos only; the
    // video falls back to the groups.
    let rule_list = [rule([5, 3, 101, 20201, 1, 2]), rule([1, 1, 0, 0, 0, 3])];
    let entries = [
        entry(2, [5, 5, 5, 5], 8080, b"rule"),
        entry(3, [6, 6, 6, 6], 443, b"chat rule"),
    ];
    let rules = table(UIN, &rule_list, &entries);
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&rules))]);
    let routed = decode_sns_cdn_routes(&input, &account).unwrap();
    assert_eq!(
        routed.photo.config.server_ips,
        [std::net::Ipv4Addr::new(5, 5, 5, 5)]
    );
    assert_eq!(
        (
            routed.photo.ports.as_slice(),
            routed.photo.config.front_id,
            routed.photo.location()
        ),
        (&[8080][..], 502, (11, 22, 33))
    );
    assert_eq!((routed.photo.rule.app, routed.photo.rule.op), (101, 1));
    assert_eq!(routed.video.config.auth_key, b"sns");
    assert_eq!(
        format!("{routed:?}"),
        "photo: rule 5 5.5.5.5 ports 8080 tls 0 quic 0; \
         video: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0; \
         video download: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0; \
         thumbnail download: SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0"
    );
    // A table naming another UIN is refused.
    let foreign = table(99, &rule_list, &entries);
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&foreign))]);
    assert!(decode_sns_cdn_routes(&input, &account).is_err());
}

#[test]
fn non_winning_targetless_rules_do_not_veto_moments_routes() {
    let account = state();
    let targetless = |seq, biz, app, file, op| {
        [
            p::uint(1, seq),
            p::uint(2, biz),
            p::uint(3, app),
            p::uint(4, file),
            p::uint(5, op),
        ]
        .concat()
    };
    let valid = rule([5, 3, 0, 0, 1, 2]);
    let entries = [entry(2, [5, 5, 5, 5], 443, b"rule")];
    for other in [
        targetless(1, 1, 0, 7, 0),
        targetless(9, 3, 0, 0, 1),
        rule([1, 1, 0, 7, 0, 0]),
    ] {
        let rules = table(UIN, &[other, valid.clone()], &entries);
        let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&rules))]);
        let routed = decode_sns_cdn_routes(&input, &account).unwrap();
        assert_eq!(routed.photo.config.auth_key, b"rule");
        assert_eq!(routed.video.config.auth_key, b"rule");
    }
    // A higher-priority matching rule without a target still fails rather than
    // falling through to a lower-priority rule or legacy group.
    let broken = table(UIN, &[targetless(1, 3, 0, 0, 1), valid], &entries);
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&broken))]);
    assert!(decode_sns_cdn_routes(&input, &account).is_err());
}

#[test]
fn an_unusable_app_group_neither_blocks_a_rule_nor_the_moments_group() {
    let account = state();
    // AppDnsInfo without an address can't be used.
    let empty_app = [
        p::uint(1, 1),
        p::uint(2, u64::from(UIN)),
        p::bytes(8, &p::buffer(b"app")),
    ]
    .concat();
    let rules = table(
        UIN,
        &[rule([5, 3, 0, 0, 1, 2])],
        &[entry(2, [5, 5, 5, 5], 443, b"rule")],
    );
    let with_rule = bootstrap(&[(4, empty_app.clone()), (5, p::buffer(&rules))]);
    let routed = decode_sns_cdn_routes(&with_rule, &account).unwrap();
    assert_eq!(routed.photo.config.auth_key, b"rule");
    let without_rule = bootstrap(&[(3, group("9.9.9.9", b"sns")), (4, empty_app)]);
    let routed = decode_sns_cdn_routes(&without_rule, &account).unwrap();
    assert_eq!(routed.video.config.auth_key, b"sns");
}

#[test]
fn routes_carry_the_entry_flags_and_the_group_ports() {
    let account = state();
    // A rule entry offering TLS (field 21) and QUIC (field 13, packed), with
    // packed TCP ports.
    let flagged = [
        p::uint(1, 2),
        p::uint(2, 502),
        p::int32(3, u32::from_le_bytes([5, 5, 5, 5]) as i32),
        p::bytes(7, &[p::varint(443), p::varint(80)].concat()),
        p::bytes(8, b"rule"),
        p::bytes(13, &p::varint(1)),
        p::uint(21, 1),
    ]
    .concat();
    let rules = table(UIN, &[rule([5, 3, 0, 0, 1, 2])], &[flagged]);
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&rules))]);
    let routed = decode_sns_cdn_routes(&input, &account).unwrap();
    assert_eq!(
        routed.video.to_string(),
        "rule 5 5.5.5.5 ports 443,80 tls 1 quic 1"
    );
    // An older group's first FrontIPPortList entry gives its ports
    // (CDNDnsPortInfo field 2, packed); a second entry is not read.
    let ports = |list: &[u64]| {
        let packed: Vec<u8> = list.iter().flat_map(|v| p::varint(*v)).collect();
        p::bytes(
            12,
            &[p::uint(1, list.len() as u64), p::bytes(2, &packed)].concat(),
        )
    };
    let with_ports = [group("9.9.9.9", b"sns"), ports(&[80, 8080]), ports(&[9999])].concat();
    let routes = decode_sns_cdn_routes(&bootstrap(&[(3, with_ports)]), &account).unwrap();
    assert_eq!(routes.photo.ports, [80, 8080]);
    // A malformed TLS flag reads as no TLS, which an upload refuses, rather
    // than failing the routes.
    let malformed = [
        p::uint(1, 2),
        p::uint(2, 502),
        p::int32(3, u32::from_le_bytes([5, 5, 5, 5]) as i32),
        p::uint(7, 443),
        p::bytes(8, b"rule"),
        p::bytes(21, b"x"),
    ]
    .concat();
    let rules = table(UIN, &[rule([5, 3, 0, 0, 1, 2])], &[malformed]);
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&rules))]);
    let routed = decode_sns_cdn_routes(&input, &account).unwrap();
    assert!(!routed.video.tls);
}

#[test]
fn the_moments_group_is_read_from_hand_written_bytes() {
    // A GetCDNDnsResponse written by hand from the official field table
    // (1 BaseResponse, 2 DnsInfo, 3 SnsDnsInfo), with synthetic values. Not
    // produced by this crate.
    let input = hex::decode(concat!(
        "0a020800",               // 1 BaseResponse {1 Ret 0}
        "121a",                   // 2 DnsInfo, 26 bytes:
        "0801",                   //   1 Ver 1
        "108d98ac50",             //   2 Uin 0x0a0b0c0d
        "32090a07382e382e382e38", //   6 {1 "8.8.8.8"}
        "4206080212020707",       //   8 AuthKey {1 iLen 2, 2 07 07}
        "1a1a",                   // 3 SnsDnsInfo, 26 bytes:
        "0801",                   //   1 Ver 1
        "108d98ac50",             //   2 Uin 0x0a0b0c0d
        "32090a07392e392e392e39", //   6 {1 "9.9.9.9"}
        "4206080212020808",       //   8 AuthKey {1 iLen 2, 2 08 08}
    ))
    .unwrap();
    let routes = decode_sns_cdn_routes(&input, &state()).unwrap();
    assert_eq!(
        routes.photo.config.server_ips,
        [std::net::Ipv4Addr::new(9, 9, 9, 9)]
    );
    assert_eq!(routes.photo.config.auth_key, [8, 8]);
}

/// Builds the reply to one connection's request.
type Respond = Box<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>;

/// A scripted CDN: refuses the first `refuse` connections, then answers each
/// accepted connection's request with `respond`.
struct Cdn {
    refuse: Mutex<usize>,
    respond: Respond,
    /// Whether the transport opens TLS connections.
    tls: bool,
    /// Plain connections: host and port.
    attempts: Mutex<Vec<(String, u16)>>,
    /// TLS connections: host, port and SNI.
    tls_attempts: Mutex<Vec<(String, u16, String)>>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[derive(Clone)]
struct Streams(Arc<Cdn>);

struct Connection {
    cdn: Arc<Cdn>,
    index: usize,
    reply: Option<Vec<u8>>,
}

impl Streams {
    fn new(refuse: usize, respond: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static) -> Self {
        Self(Arc::new(Cdn {
            refuse: Mutex::new(refuse),
            respond: Box::new(respond),
            tls: true,
            attempts: Mutex::default(),
            tls_attempts: Mutex::default(),
            requests: Arc::default(),
        }))
    }
    /// A transport that opens plain connections only, as the trait's default.
    fn without_tls(respond: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let mut cdn = Arc::try_unwrap(Self::new(0, respond).0).ok().unwrap();
        cdn.tls = false;
        Self(Arc::new(cdn))
    }
    fn requests(&self) -> Vec<Vec<u8>> {
        self.0.requests.lock().unwrap().clone()
    }
    fn attempts(&self) -> Vec<(String, u16)> {
        self.0.attempts.lock().unwrap().clone()
    }
    fn tls_attempts(&self) -> Vec<(String, u16, String)> {
        self.0.tls_attempts.lock().unwrap().clone()
    }
    /// An accepted connection, or the next scripted refusal.
    fn open(&self) -> Result<Box<dyn AsyncByteStream>> {
        let mut refuse = self.0.refuse.lock().unwrap();
        if *refuse > 0 {
            *refuse -= 1;
            return Err(anyhow::Error::new(TransportError::Disconnected));
        }
        let mut requests = self.0.requests.lock().unwrap();
        requests.push(vec![]);
        Ok(Box::new(Connection {
            cdn: self.0.clone(),
            index: requests.len() - 1,
            reply: None,
        }))
    }
}

impl StreamTransport for Streams {
    fn connect<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move {
            self.0
                .attempts
                .lock()
                .unwrap()
                .push((host.to_owned(), port));
            self.open()
        })
    }

    fn connect_tls<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        server_name: &'a str,
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        Box::pin(async move {
            if !self.0.tls {
                return Err(anyhow::Error::new(TransportError::TlsUnsupported));
            }
            self.0.tls_attempts.lock().unwrap().push((
                host.to_owned(),
                port,
                server_name.to_owned(),
            ));
            self.open()
        })
    }
}

impl AsyncByteStream for Connection {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<ReadOutcome>> {
        Box::pin(async move {
            if self.reply.is_none() {
                let request = self.cdn.requests.lock().unwrap()[self.index].clone();
                self.reply = Some((self.cdn.respond)(&request));
            }
            let reply = self.reply.as_mut().unwrap();
            if reply.is_empty() {
                return Ok(ReadOutcome::Eof);
            }
            let n = reply.len().min(buf.len());
            buf[..n].copy_from_slice(&reply[..n]);
            reply.drain(..n);
            Ok(ReadOutcome::Bytes(n))
        })
    }
    fn write_all<'a>(
        &'a mut self,
        buf: &'a [u8],
        _: Duration,
    ) -> crate::transport::TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            self.cdn.requests.lock().unwrap()[self.index].extend_from_slice(buf);
            Ok(())
        })
    }
    fn close<'a>(&'a mut self) -> crate::transport::TransportFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// The fields of a photo frame, `filedata`'s length and the bytes after it.
fn frame_request(request: &[u8]) -> (Vec<(String, Vec<u8>)>, Vec<u8>) {
    assert_eq!(request[0], 0xab);
    let total = u32::from_be_bytes(request[1..5].try_into().unwrap()) as usize;
    assert_eq!(total, request.len());
    let mut rest = &request[25..];
    let mut fields = Vec::new();
    loop {
        let klen = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let key = String::from_utf8(rest[4..4 + klen].to_vec()).unwrap();
        let vlen = u32::from_be_bytes(rest[4 + klen..8 + klen].try_into().unwrap()) as usize;
        rest = &rest[8 + klen..];
        if key == "filedata" {
            assert_eq!(rest.len(), vlen);
            return (fields, rest.to_vec());
        }
        fields.push((key, rest[..vlen].to_vec()));
        rest = &rest[vlen..];
    }
}

fn field<'a>(fields: &'a [(String, Vec<u8>)], key: &str) -> &'a [u8] {
    &fields.iter().find(|(k, _)| k == key).unwrap().1
}

fn reply_frame(pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let body = kv(pairs);
    let mut out = wire::frame_header(u32::try_from(body.len()).unwrap(), 0)
        .unwrap()
        .to_vec();
    out.extend(body);
    out
}

fn photo() -> SnsUpload {
    SnsUpload {
        kind: SnsUploadKind::Photo,
        data: b"\xff\xd8synthetic jpeg\xff\xd9".to_vec(),
        file_key: sns_photo_file_key(1_700_000_000_123, 0),
        width: 1440,
        height: 1080,
        cover: None,
    }
}

const PHOTO_KEYS: [&str; 41] = [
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
    "rsaver",
    "rsavalue",
    "filetype",
    "wxchattype",
    "taskid",
    "totalsize",
    "rawtotalsize",
    "lastretcode",
    "cli-quic-flag",
    "hasthumb",
    "touser",
    "compresstype",
    "enablehit",
    "existancecheck",
    "apptype",
    "filekey",
    "offset",
    "thumbtotalsize",
    "rawthumbsize",
    "rawthumbmd5",
    "thumbcrc",
    "largesvideo",
    "sourceflag",
    "advideoflag",
    "filemd5",
    "rawfilemd5",
    "filecrc",
    "file_format",
    "mid_format",
    "setofpicformat",
];

#[test]
fn a_photo_is_one_stream_frame_in_packer_order_with_the_file_last() {
    let upload = photo();
    let streams = Streams::new(0, |request| {
        let (fields, _) = frame_request(request);
        let seq = field(&fields, "seq").to_vec();
        // A progress frame, then the result.
        let mut reply = reply_frame(&[
            ("ver", b"1"),
            ("seq", &seq),
            ("retcode", b"0"),
            ("recvlen", b"4"),
        ]);
        reply.extend(reply_frame(&[
            ("ver", b"1"),
            ("seq", &seq),
            ("retcode", b"0"),
            ("recvlen", b"18"),
            ("fileurl", b"http://mmsns.example.qpic.cn/mmsns/sample/0"),
            ("thumburl", b"http://mmsns.example.qpic.cn/mmsns/sample/150"),
        ]));
        reply
    });
    let uploaded = block_on(upload_sns(
        &routes(),
        &upload,
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap();
    // The route offers TLS: one TLS connection on 443 with the official SNI,
    // no plain one.
    assert_eq!(
        streams.tls_attempts(),
        [("9.9.9.9".into(), 443, "sni.wxapp.tc.qq.com".into())]
    );
    assert!(streams.attempts().is_empty());
    let [request] = streams.requests().try_into().unwrap();
    assert_eq!(&request[5..7], &[0x27, 0x12]);
    assert_eq!(&request[7..11], &UIN.to_le_bytes());
    let (fields, file) = frame_request(&request);
    assert_eq!(
        fields.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        PHOTO_KEYS
    );
    assert_eq!(file, upload.data);
    let md5 = hex::encode(crate::crypto::md5(&upload.data));
    let crc = adler32_zero(&upload.data).to_string();
    for (key, value) in [
        ("rsaver", "1"),
        ("filetype", "20201"),
        ("apptype", "101"),
        ("weixinnum", "168496141"),
        ("totalsize", "18"),
        ("enablehit", "0"),
        ("existancecheck", "0"),
        ("touser", ""),
        ("filekey", "publish_1700000000123_0"),
        ("filemd5", md5.as_str()),
        ("filecrc", crc.as_str()),
    ] {
        assert_eq!(field(&fields, key), value.as_bytes(), "{key}");
    }
    assert_eq!(field(&fields, "rsavalue").len(), 128);
    assert_eq!(field(&fields, "authkey"), b"sns");
    assert_eq!(
        uploaded,
        SnsUploaded {
            url: "http://mmsns.example.qpic.cn/mmsns/sample/0".into(),
            thumb_url: "http://mmsns.example.qpic.cn/mmsns/sample/150".into(),
            md5,
            total_size: 18,
        }
    );
}

#[test]
fn a_refused_photo_is_a_service_refusal_and_no_connection_sends_nothing() {
    let refusing = Streams::new(0, |request| {
        let (fields, _) = frame_request(request);
        reply_frame(&[
            ("ver", b"1"),
            ("seq", field(&fields, "seq")),
            ("retcode", b"-5103059"),
        ])
    });
    let error = block_on(upload_sns(
        &routes(),
        &photo(),
        &refusing,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    let refusal = ServiceRejected::find(&error).unwrap();
    assert!(matches!(refusal.service, Service::CdnUpload));
    assert_eq!(refusal.code, -5_103_059);
    assert_eq!(refusing.requests().len(), 1);
    // The CDN closes the connection after the request: the error says where
    // and shows the reply bytes that came first.
    let reset = Streams::new(0, |_| b"HTTP/1.".to_vec());
    let error = block_on(upload_sns(
        &routes(),
        &photo(),
        &reset,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(!error.is::<crate::NativeRequestNotSubmitted>());
    let message = format!("{error:#}");
    assert!(
        message.starts_with(
            "Moments photo upload to 9.9.9.9:443 (SnsDnsInfo 9.9.9.9 ports 443,80 tls 1 quic 0)"
        ) && message.contains("closed before its reply, after sending, 7 reply bytes received")
            && message.contains("(first 7: 485454502f312e)"),
        "{message}"
    );
    // Every address refuses the connection: nothing was sent.
    let closed = Streams::new(usize::MAX, |_| vec![]);
    let error = block_on(upload_sns(
        &routes(),
        &photo(),
        &closed,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(error.is::<crate::NativeRequestNotSubmitted>());
    assert_eq!(closed.tls_attempts().len(), 1);
    assert!(closed.requests().is_empty());
}

#[test]
fn the_default_transport_opens_no_tls() {
    struct PlainOnly;
    impl StreamTransport for PlainOnly {
        fn connect<'a>(
            &'a self,
            _: &'a str,
            _: u16,
            _: Duration,
        ) -> crate::transport::TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
            Box::pin(async { anyhow::bail!("not used") })
        }
    }
    let error = block_on(PlainOnly.connect_tls(
        "9.9.9.9",
        443,
        "sni.wxapp.tc.qq.com",
        Duration::from_secs(1),
    ))
    .err()
    .unwrap();
    assert_eq!(
        error.downcast_ref::<TransportError>(),
        Some(&TransportError::TlsUnsupported)
    );
}

#[test]
fn a_photo_without_tls_on_the_host_or_the_route_fails_before_sending() {
    // The host opens no TLS: nothing is sent, and the upload says why.
    let streams = Streams::without_tls(|_| vec![]);
    let error = block_on(upload_sns(
        &routes(),
        &photo(),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(error.is::<crate::NativeRequestNotSubmitted>());
    let reason = error.downcast_ref::<SnsCarrierUnsupported>();
    assert_eq!(reason, Some(&SnsCarrierUnsupported::Tls));
    assert!(streams.requests().is_empty() && streams.attempts().is_empty());
    // A route offering no TLS: uploads are never sent unencrypted, so
    // nothing is tried, neither plain nor TLS.
    let plain = table(
        UIN,
        &[rule([5, 3, 0, 0, 1, 2])],
        &[entry(2, [5, 5, 5, 5], 443, b"rule")],
    );
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&plain))]);
    let routes = decode_sns_cdn_routes(&input, &state()).unwrap();
    let streams = Streams::new(0, |_| vec![]);
    let error = block_on(upload_sns(
        &routes,
        &photo(),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(error.is::<crate::NativeRequestNotSubmitted>());
    let reason = error.downcast_ref::<SnsCarrierUnsupported>();
    assert_eq!(reason, Some(&SnsCarrierUnsupported::RouteWithoutTls));
    assert!(streams.attempts().is_empty() && streams.tls_attempts().is_empty());
}

fn http_reply(status: u16, pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let body = kv(pairs);
    let mut out = format!(
        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend(body);
    out
}

/// A step request's path, `C-Seq` and fields.
fn step_request(request: &[u8]) -> (String, String, Vec<(String, Vec<u8>)>) {
    let end = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&request[..end]).unwrap();
    let path = head.split(' ').nth(1).unwrap().to_owned();
    let cseq = head.split("C-Seq: ").nth(1).unwrap().to_owned();
    let mut rest = &request[end + 4..];
    let mut fields = Vec::new();
    while !rest.is_empty() {
        let klen = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        let key = String::from_utf8(rest[4..4 + klen].to_vec()).unwrap();
        let vlen = u32::from_be_bytes(rest[4 + klen..8 + klen].try_into().unwrap()) as usize;
        fields.push((key, rest[8 + klen..8 + klen + vlen].to_vec()));
        rest = &rest[8 + klen + vlen..];
    }
    (path, cseq, fields)
}

fn video(size: usize) -> SnsUpload {
    SnsUpload {
        kind: SnsUploadKind::Video,
        data: vec![7; size],
        file_key: "video_key".into(),
        width: 720,
        height: 1280,
        cover: Some(b"\xff\xd8cover\xff\xd9".to_vec()),
    }
}

#[test]
fn a_video_takes_apply_blocks_and_fin_over_http() {
    let upload = video(SNS_VIDEO_BLOCK_BYTES + 10);
    let streams = Streams::new(0, |request| {
        let (path, cseq, fields) = step_request(request);
        let seq = field(&fields, "seq").to_vec();
        assert_eq!(cseq.as_bytes(), seq.as_slice());
        let common: [(&str, &[u8]); 3] = [("seq", &seq), ("retcode", b"0"), ("ver", b"1")];
        let mut pairs = common.to_vec();
        match path.as_str() {
            "/sns/apply" => {
                pairs.push(("upinfo", b"UPINFO"));
                pairs.push((
                    "thumburl",
                    b"http://snsvideo.example.qq.com/102/20250/cover",
                ));
            }
            "/sns/uploadblock" => {
                let etag = if field(&fields, "rangestart") == b"0" {
                    &b"tag0"[..]
                } else {
                    b"tag1"
                };
                pairs.push(("etag", etag));
            }
            "/sns/fin" => pairs.push((
                "fileurl",
                b"http://snsvideo.example.wechat.com/102/20202/video",
            )),
            other => panic!("unexpected path {other}"),
        }
        http_reply(200, &pairs)
    });
    let uploaded = block_on(upload_sns(
        &routes(),
        &upload,
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap();
    let requests: Vec<_> = streams.requests().iter().map(|r| step_request(r)).collect();
    let paths: Vec<_> = requests.iter().map(|(p, ..)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/sns/apply",
            "/sns/uploadblock",
            "/sns/uploadblock",
            "/sns/fin"
        ]
    );
    // The route offers TLS: each step on its own TLS connection to 443 with
    // the official SNI, none in plain TCP.
    let tls = ("9.9.9.9".to_owned(), 443, "sni.wxapp.tc.qq.com".to_owned());
    assert_eq!(streams.tls_attempts(), vec![tls; 4]);
    assert!(streams.attempts().is_empty());
    let apply = &requests[0].2;
    assert_eq!(field(apply, "thumbdata"), upload.cover.as_deref().unwrap());
    assert_eq!(apply.iter().filter(|(k, _)| k == "filekey").count(), 2);
    let blocks: Vec<_> = requests[1..3]
        .iter()
        .map(|(_, _, f)| field(f, "blockdata").len())
        .collect();
    assert_eq!(blocks, [SNS_VIDEO_BLOCK_BYTES, 10]);
    assert_eq!(field(&requests[2].2, "rangestart"), b"1048576");
    let fin = &requests[3].2;
    assert_eq!(
        (field(fin, "etag_0"), field(fin, "etag_1")),
        (&b"tag0"[..], &b"tag1"[..])
    );
    // One task across the steps, a new sequence for each request.
    let tasks: std::collections::BTreeSet<_> = requests
        .iter()
        .map(|(_, _, f)| field(f, "taskid").to_vec())
        .collect();
    let seqs: std::collections::BTreeSet<_> = requests.iter().map(|(_, s, _)| s.clone()).collect();
    assert_eq!((tasks.len(), seqs.len()), (1, 4));
    assert_eq!(
        (uploaded.url.as_str(), uploaded.thumb_url.as_str()),
        (
            "http://snsvideo.example.wechat.com/102/20202/video",
            "http://snsvideo.example.qq.com/102/20250/cover"
        )
    );
}

#[test]
fn a_video_without_tls_on_the_route_or_the_host_fails_before_sending() {
    // A route offering no TLS: never sent in the clear, nothing is tried.
    let plain = table(
        UIN,
        &[rule([5, 3, 0, 0, 1, 2])],
        &[entry(2, [5, 5, 5, 5], 443, b"rule")],
    );
    let input = bootstrap(&[(3, group("9.9.9.9", b"sns")), (5, p::buffer(&plain))]);
    let routes = decode_sns_cdn_routes(&input, &state()).unwrap();
    let streams = Streams::new(0, |_| vec![]);
    let error = block_on(upload_sns(
        &routes,
        &video(10),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(error.is::<crate::NativeRequestNotSubmitted>());
    let reason = error.downcast_ref::<SnsCarrierUnsupported>();
    assert_eq!(reason, Some(&SnsCarrierUnsupported::RouteWithoutTls));
    assert!(streams.attempts().is_empty() && streams.tls_attempts().is_empty());
    // A TLS route on a host without TLS: nothing is sent.
    let streams = Streams::without_tls(|_| vec![]);
    let error = block_on(upload_sns(
        &self::routes(),
        &video(10),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    assert!(error.is::<crate::NativeRequestNotSubmitted>());
    assert_eq!(
        error.downcast_ref::<SnsCarrierUnsupported>(),
        Some(&SnsCarrierUnsupported::Tls)
    );
    assert!(streams.requests().is_empty() && streams.attempts().is_empty());
}

#[test]
fn a_failed_tls_connection_moves_to_the_next_address_over_tls_only() {
    // A Moments group with two addresses; the first refuses the connection.
    let two = [
        p::uint(1, 1),
        p::uint(2, u64::from(UIN)),
        p::bytes(6, &p::bytes(1, b"9.9.9.9")),
        p::bytes(6, &p::bytes(1, b"8.8.4.4")),
        p::bytes(8, &p::buffer(b"sns")),
    ]
    .concat();
    let routes = decode_sns_cdn_routes(&bootstrap(&[(3, two)]), &state()).unwrap();
    let streams = Streams::new(1, |request| {
        let (fields, _) = frame_request(request);
        let seq = field(&fields, "seq").to_vec();
        reply_frame(&[
            ("ver", b"1"),
            ("seq", &seq),
            ("retcode", b"0"),
            ("fileurl", b"http://mmsns.example.qpic.cn/mmsns/sample/0"),
            ("thumburl", b"http://mmsns.example.qpic.cn/mmsns/sample/150"),
        ])
    });
    block_on(upload_sns(
        &routes,
        &photo(),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap();
    let sni = "sni.wxapp.tc.qq.com".to_owned();
    assert_eq!(
        streams.tls_attempts(),
        [
            ("9.9.9.9".to_owned(), 443, sni.clone()),
            ("8.8.4.4".to_owned(), 443, sni)
        ]
    );
    assert!(streams.attempts().is_empty());
}

#[test]
fn a_refused_step_stops_the_upload() {
    let streams = Streams::new(0, |_| http_reply(400, &[]));
    let error = block_on(upload_sns(
        &routes(),
        &video(10),
        &streams,
        Duration::from_secs(5),
    ))
    .unwrap_err();
    let status = crate::CdnHttpStatus::find(&error).unwrap();
    assert!(status.is_refusal());
    assert_eq!(streams.requests().len(), 1);
}

#[test]
fn invalid_uploads_are_refused_before_any_connection() {
    let streams = Streams::new(0, |_| vec![]);
    let mut video_without_cover = photo();
    video_without_cover.kind = SnsUploadKind::Video;
    let mut bad_key = photo();
    bad_key.file_key = "no spaces".into();
    let mut empty = photo();
    empty.data.clear();
    for upload in [video_without_cover, bad_key, empty] {
        let error = block_on(upload_sns(
            &routes(),
            &upload,
            &streams,
            Duration::from_secs(5),
        ))
        .unwrap_err();
        assert!(error.is::<crate::NativeRequestNotSubmitted>());
    }
    assert!(streams.attempts().is_empty() && streams.tls_attempts().is_empty());
}
