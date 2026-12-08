//! Moments uploads against a request handler. The checked field values come
//! from the official Linux 4.1.13.26 client's upload parameters (business type
//! 3, app and file types, plain sizes, no recipient); the CDN replies are
//! written by hand with synthetic addresses.
use super::*;
use crate::media::tests::{block_on, client, PostHttp, RecordingClock};

fn text(fields: &CdnFields, key: &str) -> String {
    String::from_utf8(fields.get(key).cloned().unwrap_or_default()).unwrap()
}

fn reply(entries: &[(&str, &str)]) -> CdnFields {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.as_bytes().to_vec()))
        .collect()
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

fn run(
    upload: &SnsUpload,
    post: impl FnMut(&str, &CdnFields) -> Result<CdnFields> + Send,
) -> Result<SnsUploaded> {
    let (http, clock) = (PostHttp::new(post), RecordingClock::new(1_700_000_000));
    block_on(client().upload_sns_async(upload, &http, &clock))
}

#[test]
fn a_photo_is_one_plain_single_phase_request() {
    let upload = photo();
    let mut seen = Vec::new();
    let uploaded = run(&upload, |path, fields| {
        seen.push((path.to_owned(), fields.clone()));
        Ok(reply(&[
            ("retcode", "0"),
            ("seq", "1"),
            ("recvlen", "18"),
            ("fileurl", "http://mmsns.example.qpic.cn/mmsns/sample/0"),
            ("thumburl", "http://mmsns.example.qpic.cn/mmsns/sample/150"),
        ]))
    })
    .unwrap();
    let [(path, fields)] = seen.as_slice() else {
        panic!("one request expected");
    };
    assert_eq!(path, "/snsuploadbig");
    for (key, value) in [
        ("apptype", "101"),
        ("filetype", "20201"),
        ("safeproto", "1"),
        ("enablehit", "0"),
        ("hasthumb", "0"),
        ("totalsize", "18"),
        ("rawtotalsize", "18"),
        ("imgwidth", "1440"),
        ("imgheight", "1080"),
        ("touser", ""),
        ("filekey", "publish_1700000000123_0"),
    ] {
        assert_eq!(text(fields, key), value, "{key}");
    }
    // The file goes as it is: no encryption, no padding.
    assert_eq!(fields["filedata"], upload.data);
    let md5 = hex::encode(crate::crypto::md5(&upload.data));
    assert_eq!(text(fields, "filemd5"), md5);
    assert!(!fields.contains_key("aeskey") && !fields.contains_key("rsavalue"));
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
fn a_refused_or_failed_upload_is_never_sent_again() {
    let mut requests = 0;
    let error = run(&photo(), |_, _| {
        requests += 1;
        Ok(reply(&[("retcode", "-5103059")]))
    })
    .unwrap_err();
    assert_eq!(requests, 1);
    let rejected = ServiceRejected::find(&error).unwrap();
    assert!(matches!(rejected.service, Service::CdnUpload));
    let mut requests = 0;
    let error = run(&photo(), |_, _| {
        requests += 1;
        Err(anyhow::Error::new(TransportError::Timeout))
    })
    .unwrap_err();
    assert_eq!(requests, 1);
    assert!(ServiceRejected::find(&error).is_none());
    // An accepted reply without the addresses the post needs is no upload.
    assert!(run(&photo(), |_, _| Ok(reply(&[("retcode", "0")]))).is_err());
    assert!(run(&photo(), |_, _| {
        Ok(reply(&[
            ("retcode", "0"),
            ("fileurl", "http://evil.example/0"),
            ("thumburl", "http://mmsns.example.qpic.cn/mmsns/sample/150"),
        ]))
    })
    .is_err());
}

#[test]
fn a_video_takes_apply_blocks_and_fin_with_its_cover_inline() {
    let upload = SnsUpload {
        kind: SnsUploadKind::Video,
        data: vec![7; SNS_VIDEO_BLOCK_BYTES + 5],
        file_key: "0123456789abcdef0123456789abcdef_1700000000123".into(),
        width: 1280,
        height: 720,
        cover: Some(b"\xff\xd8cover\xff\xd9".to_vec()),
    };
    let mut seen = Vec::new();
    let uploaded = run(&upload, |path, fields| {
        seen.push((path.to_owned(), fields.clone()));
        Ok(match path.rsplit('/').next().unwrap() {
            "apply" => reply(&[
                ("retcode", "0"),
                ("upinfo", "synthetic-upinfo"),
                (
                    "thumb_url",
                    "http://snsvideo.example.qq.com/102/20250/cover",
                ),
            ]),
            "uploadblock" => {
                let offset = text(fields, "offset");
                reply(&[("retcode", "0"), ("etag", &format!("etag-{offset}"))])
            }
            _ => reply(&[
                ("retcode", "0"),
                (
                    "file_url",
                    "http://snsvideo.example.wechat.com/102/20202/video",
                ),
            ]),
        })
    })
    .unwrap();
    let paths: Vec<_> = seen.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/sns/12345/1/20202/apply",
            "/sns/12345/2/20202/uploadblock",
            "/sns/12345/3/20202/uploadblock",
            "/sns/12345/4/20202/fin",
        ]
    );
    let apply = &seen[0].1;
    for (key, value) in [
        ("apptype", "102"),
        ("filetype", "20202"),
        ("type", "20202"),
        ("safeproto", "0"),
        ("largesvideo", "30"),
        ("hasthumb", "1"),
        ("rawthumbsize", "9"),
        ("thumbtotalsize", "9"),
    ] {
        assert_eq!(text(apply, key), value, "{key}");
    }
    assert_eq!(apply["thumbdata"], b"\xff\xd8cover\xff\xd9");
    assert!(!apply.contains_key("filedata") && !apply.contains_key("touser"));
    let blocks: Vec<_> = seen[1..3]
        .iter()
        .map(|(_, f)| (text(f, "offset"), f["blockdata"].len(), text(f, "upinfo")))
        .collect();
    assert_eq!(
        blocks,
        [
            ("0".into(), SNS_VIDEO_BLOCK_BYTES, "synthetic-upinfo".into()),
            (
                SNS_VIDEO_BLOCK_BYTES.to_string(),
                5,
                "synthetic-upinfo".into()
            ),
        ]
    );
    let fin = &seen[3].1;
    assert_eq!(text(fin, "blocksum"), "2");
    assert_eq!(text(fin, "etag_0"), "etag-0");
    assert_eq!(text(fin, "etag_1"), format!("etag-{SNS_VIDEO_BLOCK_BYTES}"));
    assert_eq!(
        (uploaded.url.as_str(), uploaded.thumb_url.as_str()),
        (
            "http://snsvideo.example.wechat.com/102/20202/video",
            "http://snsvideo.example.qq.com/102/20250/cover"
        )
    );
}

#[test]
fn the_moments_route_is_the_third_getcdndns_group() {
    // A GetCDNDnsResponse written by hand from the official Linux 4.1.13.26
    // field table (1 BaseResponse, 2 DnsInfo, 3 SnsDnsInfo), each group in the
    // CDNDnsInfo layout (1 Ver, 2 Uin, 6 an address record {1 IP string},
    // 8 AuthKey as SKBuiltinBuffer_t), with synthetic values. Not produced by
    // this crate.
    let input = hex::decode(concat!(
        "0a020800",               // 1 BaseResponse {1 Ret 0}
        "1217",                   // 2 DnsInfo, 23 bytes:
        "0801",                   //   1 Ver 1
        "102a",                   //   2 Uin 42
        "32090a07382e382e382e38", //   6 {1 "8.8.8.8"}
        "4206080212020707",       //   8 AuthKey {1 iLen 2, 2 07 07}
        "1a17",                   // 3 SnsDnsInfo, 23 bytes:
        "0801",                   //   1 Ver 1
        "102a",                   //   2 Uin 42
        "32090a07392e392e392e39", //   6 {1 "9.9.9.9"}
        "4206080212020707",       //   8 AuthKey {1 iLen 2, 2 07 07}
    ))
    .unwrap();
    let state = AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: b"0123456789abcdef".to_vec(),
            device_type: "UnifiedPCLinux x86_64".into(),
            client_version: -227271398,
        },
        uin: 42,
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
    };
    let sns = decode_sns_cdn_config(&input, &state).unwrap();
    assert_eq!(sns.server_ips, vec![std::net::Ipv4Addr::new(9, 9, 9, 9)]);
    assert_eq!(
        (sns.version, sns.uin, sns.auth_key.as_slice()),
        (1, 42, &[7u8, 7][..])
    );
    let chat = decode_cdn_config(&input, &state).unwrap();
    assert_eq!(chat.server_ips, vec![std::net::Ipv4Addr::new(8, 8, 8, 8)]);
}

#[test]
fn invalid_uploads_are_refused_before_any_request() {
    let mut requests = 0;
    let mut counted = |_: &str, _: &CdnFields| -> Result<CdnFields> {
        requests += 1;
        Ok(CdnFields::new())
    };
    let mut video_without_cover = photo();
    video_without_cover.kind = SnsUploadKind::Video;
    let mut bad_key = photo();
    bad_key.file_key = "no spaces".into();
    let mut empty = photo();
    empty.data.clear();
    for upload in [video_without_cover, bad_key, empty] {
        assert!(run(&upload, &mut counted).is_err());
    }
    assert_eq!(requests, 0);
}
