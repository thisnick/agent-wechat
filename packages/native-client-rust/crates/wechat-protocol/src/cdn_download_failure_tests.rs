use super::tests::{block_on, download_reply, RecordingClock};
use super::*;
use crate::transport::{HttpResponse, TransportFuture};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

fn test_client() -> CdnClient {
    CdnClient::new(
        CdnConfig {
            version: 0,
            uin: 12345,
            client_version: 0x1800_0000,
            client_os_type: "linux".into(),
            auth_key: b"auth-key".to_vec(),
            server_ips: vec![Ipv4Addr::new(101, 226, 212, 27)],
            front_id: 0,
            location: None,
        },
        Duration::from_secs(5),
    )
    .unwrap()
}

fn test_clock() -> RecordingClock {
    RecordingClock::new(1_700_000_000)
}

struct ScriptHttp<F> {
    handler: Mutex<F>,
}

impl<F> ScriptHttp<F>
where
    F: FnMut(&HttpRequest) -> Result<HttpResponse> + Send,
{
    fn new(handler: F) -> Self {
        Self {
            handler: Mutex::new(handler),
        }
    }
}

impl<F> HttpTransport for ScriptHttp<F>
where
    F: FnMut(&HttpRequest) -> Result<HttpResponse> + Send,
{
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        let out = (self.handler.lock().unwrap())(&request);
        Box::pin(async move { out })
    }
}

fn ok_cdn_response(reply: &CdnFields) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![],
        body: pack_cdn(reply).unwrap(),
    }
}

fn make_selected_video_fixture(
    delivered_len: usize,
    advertised_len: u64,
) -> (MediaDescriptor, Vec<u8>, Vec<u8>, String) {
    let raw: Vec<u8> = (0..delivered_len).map(|i| ((i * 31) % 251) as u8).collect();
    let key = vec![0x42u8; 16];
    let ciphertext = ecb_encrypt(&raw, &key).unwrap();
    let digest = hex::encode(md5(&raw));
    // Matches a nested 49/19 normal video plan: strict_size = false, expected_md5 = None,
    // advertised length substantially smaller than delivered length.
    let descriptor = MediaDescriptor {
        file_id: "3057020100044b3049020100020400000001".into(),
        aes_key: key,
        quality: MediaQuality::Video,
        expected_bytes: Some(advertised_len),
        expected_md5: None,
        strict_size: false,
        expires_at: None,
    };
    (descriptor, raw, ciphertext, digest)
}

fn build_selected_reply(
    req: &CdnFields,
    descriptor: &MediaDescriptor,
    ciphertext: &[u8],
    digest: &str,
    sub_ftype: Option<i64>,
) -> CdnFields {
    let mut reply = download_reply(req, descriptor, ciphertext);
    put(&mut reply, "istrans", 13);
    put(&mut reply, "videoformat", 1);
    put(&mut reply, "backsrcnum", 0);
    if let Some(v) = sub_ftype {
        put(&mut reply, "substituteftype", v);
    }
    reply.insert("rawfilemd5".into(), digest.as_bytes().to_vec());
    reply
}

#[test]
fn zero_sentinel_substituteftype_and_rsppicformat_do_not_trigger_drift() {
    let (descriptor, raw, ciphertext, digest) = make_selected_video_fixture(150_000, 80_000);

    // 1. Chunk 0 carries substituteftype=9, subsequent chunks carry 0 (or vice versa),
    // or all chunks carry 0: every case succeeds with full digest verification.
    for (first, later, expected_sub) in [
        (Some(9), Some(0), Some(9)),
        (Some(0), Some(9), Some(9)),
        (Some(4), Some(0), Some(4)),
        (Some(0), Some(0), None),
    ] {
        let http = ScriptHttp::new(|request: &HttpRequest| {
            let fields = unpack_cdn(&request.body)?;
            let start = integer(&fields, "rangestart")?;
            let sub = if start == 0 { first } else { later };
            Ok(ok_cdn_response(&build_selected_reply(
                &fields,
                &descriptor,
                &ciphertext,
                &digest,
                sub,
            )))
        });
        let clock = test_clock();
        let downloaded = block_on(test_client().download_async(&descriptor, &http, &clock))
            .expect("zero sentinel must not fail download");
        assert_eq!(downloaded.bytes, raw);
        assert_eq!(downloaded.md5, digest);
        assert_eq!(downloaded.substituted_filetype, expected_sub);
        assert_eq!(downloaded.advertised_size_matches, Some(false));
    }

    // 2. Two distinct non-zero substituteftype values (4 -> 9) are still rejected with a typed cause.
    let http = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        let sub = if start == 0 { Some(4) } else { Some(9) };
        Ok(ok_cdn_response(&build_selected_reply(
            &fields,
            &descriptor,
            &ciphertext,
            &digest,
            sub,
        )))
    });
    let clock = test_clock();
    let error = block_on(test_client().download_async(&descriptor, &http, &clock))
        .err()
        .expect("distinct non-zero substituteftype must fail");
    let failure = CdnDownloadFailure::find(&error).expect("typed failure");
    assert_eq!(
        failure.cause,
        CdnDownloadFailureCause::RepresentationFieldChanged
    );
    assert_eq!(failure.field, Some("substituteftype"));
    assert_eq!(failure.position, 65_536);
    assert_eq!(failure.actual, Some(9));

    // 3. Multi-range transcoded Original JPEG: rsppicformat/substituteftype 1 -> 0 succeeds,
    // while 1 -> 2 fails with RepresentationFieldChanged.
    let key = [0x55u8; 16];
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
    jpeg.extend((0..140_000usize).map(|i| (i % 251) as u8));
    let jpeg_ct = ecb_encrypt(&jpeg, &key).unwrap();
    let img_desc = MediaDescriptor {
        file_id: "305f020100044b3049020100020400000001".into(),
        aes_key: key.to_vec(),
        quality: MediaQuality::Original,
        expected_bytes: Some(50_000),
        expected_md5: Some("11111111111111111111111111111111".into()),
        strict_size: false,
        expires_at: None,
    };
    let http_ok = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        let mut reply = download_reply(&fields, &img_desc, &jpeg_ct);
        let v = if start == 0 { 1 } else { 0 };
        put(&mut reply, "rsppicformat", v);
        put(&mut reply, "substituteftype", v);
        Ok(ok_cdn_response(&reply))
    });
    let clock = test_clock();
    let img = block_on(test_client().download_async(&img_desc, &http_ok, &clock))
        .expect("zero sentinel on later JPEG ranges must succeed");
    assert_eq!(img.bytes, jpeg);
    assert_eq!(img.picture_format, Some(1));
    assert_eq!(img.substituted_filetype, Some(1));

    let http_bad = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        let mut reply = download_reply(&fields, &img_desc, &jpeg_ct);
        put(&mut reply, "rsppicformat", if start == 0 { 1 } else { 2 });
        put(&mut reply, "substituteftype", 1);
        Ok(ok_cdn_response(&reply))
    });
    let clock = test_clock();
    let err = block_on(test_client().download_async(&img_desc, &http_bad, &clock))
        .err()
        .expect("rsppicformat 1 -> 2 must fail");
    let failure = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(
        failure.cause,
        CdnDownloadFailureCause::RepresentationFieldChanged
    );
    assert_eq!(failure.field, Some("rsppicformat"));
    assert_eq!(failure.position, 65_536);
    assert_eq!(failure.actual, Some(2));
}

fn run_selected_chunk1_fault(
    descriptor: &MediaDescriptor,
    raw: &[u8],
    ciphertext: &[u8],
    digest: &str,
    mutate: impl Fn(&mut CdnFields) + Send + Sync,
) -> anyhow::Error {
    let http = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        let mut reply = build_selected_reply(&fields, descriptor, ciphertext, digest, Some(9));
        put(&mut reply, "rawfilesize", raw.len() as i64);
        if start == 65_536 {
            mutate(&mut reply);
        }
        Ok(ok_cdn_response(&reply))
    });
    let clock = test_clock();
    block_on(test_client().download_async(descriptor, &http, &clock))
        .err()
        .expect("fault must fail")
}

#[test]
fn mid_transfer_video_selection_and_metadata_failures_report_typed_diagnostics() {
    let (descriptor, raw, ciphertext, digest) = make_selected_video_fixture(150_000, 80_000);
    let ct_total = ciphertext.len() as u64;
    let fake_digest = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    // 1. Video selection flips off on chunk 1 (`istrans = 0`).
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        put(r, "istrans", 0);
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::VideoSelectionChanged);
    assert_eq!(f.position, 65_536);
    assert_eq!(f.established_total, Some(ct_total));
    assert_eq!(f.established_server_selected, Some(true));
    assert_eq!(f.reply_server_selected, Some(false));
    assert_eq!(f.istrans, Some(0));
    assert_eq!(f.videoformat, Some(1));
    assert_eq!(f.ver, Some(0));
    assert_eq!(f.has_response_digest, Some(true));

    // 2. Missing rawfilemd5 on chunk 1.
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        r.remove("rawfilemd5");
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::MissingResponseDigest);
    assert_eq!(f.field, Some("rawfilemd5"));
    assert_eq!(f.position, 65_536);
    assert_eq!(f.has_response_digest, Some(false));

    // 3. Changing rawfilemd5 on chunk 1 never leaks either digest.
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        r.insert("rawfilemd5".into(), fake_digest.as_bytes().to_vec());
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::ResponseDigestChanged);
    assert_eq!(f.field, Some("rawfilemd5"));
    assert_eq!(f.position, 65_536);
    let rendered = format!("{err:#} {err:?}");
    assert!(!rendered.contains(&digest));
    assert!(!rendered.contains(fake_digest));

    // 4. Invalid/changing rawfilesize on chunk 1.
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        put(r, "rawfilesize", 0);
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::VideoResponseSizeInvalid);
    assert_eq!(f.field, Some("rawfilesize"));
    assert_eq!(f.actual, Some(0));

    // 5. Unsupported control value (`backsrcnum = 3`).
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        put(r, "backsrcnum", 3);
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::UnsupportedVideoControl);
    assert_eq!(f.field, Some("backsrcnum"));
    assert_eq!(f.actual, Some(3));

    // 6. Unknown reply field never leaks the unknown server key name.
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        r.insert("x-private-unknown-key".into(), b"secret".to_vec());
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::UnsupportedVideoControl);
    assert_eq!(f.field, None);
    let rendered = format!("{err:#} {err:?}");
    assert!(!rendered.contains("x-private-unknown-key"));
    assert!(!rendered.contains("secret"));

    // 7. Sequence mismatch on chunk 1.
    let err = run_selected_chunk1_fault(&descriptor, &raw, &ciphertext, &digest, |r| {
        put(r, "seq", 99);
    });
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::SequenceMismatch);
    assert_eq!(f.field, Some("seq"));
    assert_eq!(f.position, 65_536);
    assert_eq!(f.actual, Some(99));
}

#[test]
fn mid_transfer_range_inconsistencies_distinguish_specific_causes() {
    let (descriptor, _raw, ciphertext, digest) = make_selected_video_fixture(150_000, 80_000);
    let ct_total = ciphertext.len() as u64;

    type ReplyMutator = Box<dyn Fn(&mut CdnFields) + Send + Sync>;
    let cases: [(&str, CdnDownloadFailureCause, ReplyMutator); 5] = [
        (
            "range_start",
            CdnDownloadFailureCause::RangeStartMismatch,
            Box::new(|r| put(r, "rangestart", 0)),
        ),
        (
            "total_changed",
            CdnDownloadFailureCause::TotalSizeChanged,
            Box::new(move |r| put(r, "totalsize", (ct_total + 16) as i64)),
        ),
        (
            "range_bounds",
            CdnDownloadFailureCause::RangeBoundsInconsistent,
            Box::new(|r| put(r, "rangeend", 131_072)),
        ),
        (
            "empty_payload",
            CdnDownloadFailureCause::EmptyPayload,
            Box::new(|r| {
                r.insert("filedata".into(), vec![]);
            }),
        ),
        (
            "missing_payload",
            CdnDownloadFailureCause::ReplyFieldInvalid,
            Box::new(|r| {
                r.remove("filedata");
            }),
        ),
    ];

    for (label, expected_cause, mutate) in cases {
        let http = ScriptHttp::new(|request: &HttpRequest| {
            let fields = unpack_cdn(&request.body)?;
            let start = integer(&fields, "rangestart")?;
            let mut reply =
                build_selected_reply(&fields, &descriptor, &ciphertext, &digest, Some(9));
            if start == 65_536 {
                mutate(&mut reply);
            }
            Ok(ok_cdn_response(&reply))
        });
        let clock = test_clock();
        let err = block_on(test_client().download_async(&descriptor, &http, &clock))
            .err()
            .unwrap_or_else(|| panic!("{label} must fail"));
        let f = CdnDownloadFailure::find(&err)
            .unwrap_or_else(|| panic!("{label} must carry CdnDownloadFailure"));
        assert_eq!(f.cause, expected_cause, "{label}");
        assert_eq!(f.position, 65_536, "{label}");
        assert_eq!(f.established_total, Some(ct_total), "{label}");
        assert_eq!(f.requested_end, Some(131_071), "{label}");
        if expected_cause != CdnDownloadFailureCause::ReplyFieldInvalid {
            assert_eq!(
                err.to_string(),
                "Inconsistent CDN range response",
                "{label}"
            );
        }
    }
}

#[test]
fn unreadable_and_oversized_cdn_replies_on_pipelined_chunk_carry_typed_failure() {
    let (descriptor, _raw, ciphertext, digest) = make_selected_video_fixture(150_000, 80_000);
    let ct_total = ciphertext.len() as u64;

    // 1. Exhausted empty HTTP 200 body on range 1.
    let attempts = Arc::new(Mutex::new(0u32));
    let attempts_clone = Arc::clone(&attempts);
    let http_empty = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        if start == 65_536 {
            *attempts_clone.lock().unwrap() += 1;
            return Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: vec![],
            });
        }
        Ok(ok_cdn_response(&build_selected_reply(
            &fields,
            &descriptor,
            &ciphertext,
            &digest,
            Some(9),
        )))
    });
    let clock = test_clock();
    let err = block_on(test_client().download_async(&descriptor, &http_empty, &clock))
        .err()
        .expect("empty reply must fail after retries");
    assert_eq!(*attempts.lock().unwrap(), 6);
    assert!(is_unreadable_cdn_reply(&err));
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::ReplyEmpty);
    assert_eq!(f.position, 65_536);
    assert_eq!(f.established_total, Some(ct_total));
    assert_eq!(f.requested_end, Some(131_071));

    // 2. Exhausted unparseable HTTP 200 body on range 1 (non-encoder-produced literal bytes:
    // invalid TLV header whose declared key length exceeds the remaining buffer).
    let http_corrupt = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        if start == 65_536 {
            return Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: b"\x00\x00\x00\x20truncated-wire-reply".to_vec(),
            });
        }
        Ok(ok_cdn_response(&build_selected_reply(
            &fields,
            &descriptor,
            &ciphertext,
            &digest,
            Some(9),
        )))
    });
    let clock = test_clock();
    let err = block_on(test_client().download_async(&descriptor, &http_corrupt, &clock))
        .err()
        .expect("unreadable reply must fail after retries");
    assert!(is_unreadable_cdn_reply(&err));
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::ReplyUnreadable);
    assert_eq!(f.position, 65_536);

    // 3. Oversized HTTP 200 body fails immediately (no retries) with ReplyTooLarge,
    // both when buffered past MAX_CDN_BODY and when a budget-enforcing HttpTransport
    // aborts with TransportError::ResponseTooLarge.
    let oversized_attempts = Arc::new(Mutex::new(0u32));
    let oversized_clone = Arc::clone(&oversized_attempts);
    let http_oversized = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        if start == 65_536 {
            *oversized_clone.lock().unwrap() += 1;
            return Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: vec![0u8; MAX_CDN_BODY + 1],
            });
        }
        Ok(ok_cdn_response(&build_selected_reply(
            &fields,
            &descriptor,
            &ciphertext,
            &digest,
            Some(9),
        )))
    });
    let clock = test_clock();
    let err = block_on(test_client().download_async(&descriptor, &http_oversized, &clock))
        .err()
        .expect("oversized reply must fail");
    assert_eq!(*oversized_attempts.lock().unwrap(), 1);
    assert!(!is_unreadable_cdn_reply(&err));
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::ReplyTooLarge);
    assert_eq!(f.position, 65_536);
    assert_eq!(f.established_server_selected, Some(true));

    let transport_oversized_attempts = Arc::new(Mutex::new(0u32));
    let transport_oversized_clone = Arc::clone(&transport_oversized_attempts);
    let http_transport_oversized = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")?;
        if start == 65_536 {
            *transport_oversized_clone.lock().unwrap() += 1;
            return Err(anyhow::Error::new(TransportError::ResponseTooLarge));
        }
        Ok(ok_cdn_response(&build_selected_reply(
            &fields,
            &descriptor,
            &ciphertext,
            &digest,
            Some(9),
        )))
    });
    let clock = test_clock();
    let err =
        block_on(test_client().download_async(&descriptor, &http_transport_oversized, &clock))
            .err()
            .expect("transport ResponseTooLarge must fail");
    assert_eq!(*transport_oversized_attempts.lock().unwrap(), 1);
    assert!(!is_unreadable_cdn_reply(&err));
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::ReplyTooLarge);
    assert_eq!(f.position, 65_536);
    assert_eq!(f.established_total, Some(ct_total));
    assert_eq!(f.requested_end, Some(131_071));
    assert_eq!(f.established_server_selected, Some(true));
}

#[test]
fn range_zero_failure_leaves_established_server_selected_unset() {
    let (descriptor, _raw, ciphertext, digest) = make_selected_video_fixture(150_000, 80_000);
    let http = ScriptHttp::new(|request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let mut reply = build_selected_reply(&fields, &descriptor, &ciphertext, &digest, Some(9));
        put(&mut reply, "seq", 99);
        Ok(ok_cdn_response(&reply))
    });
    let clock = test_clock();
    let err = block_on(test_client().download_async(&descriptor, &http, &clock))
        .err()
        .expect("range 0 sequence mismatch must fail");
    let f = CdnDownloadFailure::find(&err).expect("typed failure");
    assert_eq!(f.cause, CdnDownloadFailureCause::SequenceMismatch);
    assert_eq!(f.position, 0);
    assert_eq!(f.established_total, None);
    assert_eq!(f.established_server_selected, None);
    assert_eq!(f.reply_server_selected, Some(true));
}

fn delayed_selection_download(
    raw: &[u8],
    change: impl Fn(usize, &mut CdnFields) + Send,
) -> Result<DownloadedMedia> {
    normal_selection_download(raw, false, false, Some(80_000), change)
}

fn normal_selection_download(
    raw: &[u8],
    bound: bool,
    strict: bool,
    expected_bytes: Option<u64>,
    change: impl Fn(usize, &mut CdnFields) + Send,
) -> Result<DownloadedMedia> {
    let (mut descriptor, _, _, _) = make_selected_video_fixture(1, 80_000);
    descriptor.expected_bytes = expected_bytes;
    if bound {
        descriptor.expected_md5 = Some("1".repeat(32));
    }
    descriptor.strict_size = strict;
    let plan = descriptor.clone();
    let ciphertext = ecb_encrypt(raw, &descriptor.aes_key)?;
    let digest = hex::encode(md5(raw));
    let http = ScriptHttp::new(move |request: &HttpRequest| {
        let fields = unpack_cdn(&request.body)?;
        let start = integer(&fields, "rangestart")? as usize;
        let mut reply = build_selected_reply(&fields, &descriptor, &ciphertext, &digest, Some(9));
        put(&mut reply, "rawfilesize", raw.len());
        put(&mut reply, "rsppicformat", 0);
        if start == 0 {
            reply.remove("istrans");
            reply.remove("videoformat");
        }
        change(start, &mut reply);
        Ok(ok_cdn_response(&reply))
    });
    block_on(test_client().download_async(&plan, &http, &test_clock()))
}

#[test]
fn delayed_selection_verifies_the_entire_plaintext() {
    let (_, raw, _, _) = make_selected_video_fixture(150_000, 80_000);
    for omit_initial_metadata in [false, true] {
        let download = delayed_selection_download(&raw, |start, reply| {
            if start == 0 && omit_initial_metadata {
                for key in ["rawfilemd5", "rawfilesize", "substituteftype"] {
                    reply.remove(key);
                }
                put(reply, "istrans", 0);
                put(reply, "videoformat", 0);
            }
        })
        .unwrap();
        assert_eq!(download.bytes, raw);
        assert_eq!(download.md5, hex::encode(md5(&raw)));
        assert_eq!(download.substituted_filetype, Some(9));
        assert_eq!(download.advertised_size_matches, Some(false));
    }
}

#[test]
fn delayed_selection_rejects_invalid_or_conflicting_metadata() {
    let (_, raw, _, _) = make_selected_video_fixture(150_000, 80_000);
    for case in 0..16 {
        let result = delayed_selection_download(&raw, |start, reply| match (case, start) {
            (0, 0) => put(reply, "istrans", 42),
            (1, 0) => put(reply, "rawfilemd5", "00000000000000000000000000000000"),
            (2, 0) => put(reply, "rawfilesize", 140_000),
            (3, 0) => put(reply, "substituteftype", 4),
            (4, 0) => put(reply, "isretry", 1),
            (5, 65_536) => {
                reply.remove("rawfilemd5");
            }
            (6, 65_536) => put(reply, "totalsize", 160_000),
            (7, 65_536) => put(reply, "rangestart", 65_535),
            (8, 131_072) => put(reply, "istrans", 0),
            (9, 0) => put(reply, "videoformat", "bad"),
            (10, 0) => put(reply, "rawfilemd5", "bad"),
            (11, 0) => {
                reply.remove("rawfilemd5");
                reply.get_mut("filedata").unwrap()[7] ^= 1;
            }
            (12, 65_536) => put(reply, "istrans", 0),
            (13, 0) => put(reply, "ver", 2),
            (14, 0) => {
                put(reply, "istrans", 13);
                put(reply, "videoformat", 0);
            }
            (15, 0) => {
                put(reply, "istrans", 12);
                put(reply, "videoformat", 1);
                put(reply, "substituteftype", 0);
            }
            _ => {}
        });
        assert!(result.is_err(), "accepted invalid case {case}");
        if case == 11 {
            let err = result.err().unwrap();
            assert!(
                format!("{err:#}").contains("video response checksum mismatch"),
                "{err:#}"
            );
        }
    }
}

// Synthetic 64 KiB chunks mirroring live WeChat CDN traces where a type-9
// normal video alternates `istrans=12` and `istrans=13` with a stable digest.
#[test]
fn type9_video_controls_across_ranges() {
    let (_, raw, _, _) = make_selected_video_fixture(1_110_007, 80_000);
    for (first, expected_bytes) in [
        (Some(12), Some(80_000)),
        (Some(13), Some(80_000)),
        (None, Some(80_000)),
        (Some(12), None),
    ] {
        let out = normal_selection_download(&raw, false, false, expected_bytes, |start, reply| {
            let control = match start {
                0 => first,
                524_288 | 589_824 | 983_040 => Some(12),
                _ => Some(13),
            };
            if let Some(value) = control {
                put(reply, "istrans", value);
                put(reply, "videoformat", 1);
            }
        })
        .unwrap_or_else(|e| {
            let f = CdnDownloadFailure::find(&e).unwrap();
            panic!(
                "first {first:?}: {:?} at {} (istrans {:?})",
                f.cause, f.position, f.istrans
            )
        });
        assert_eq!(out.bytes, raw);
        assert_eq!(out.md5, hex::encode(md5(&raw)));
        assert_eq!(out.substituted_filetype, Some(9));
        assert_eq!(out.advertised_size_matches, expected_bytes.map(|_| false));
    }
}

#[test]
fn type9_video_alternate_control_still_requires_consistent_data() {
    let (_, raw, _, _) = make_selected_video_fixture(730_099, 80_000);
    for fault in [
        "digest",
        "no_digest",
        "size",
        "control",
        "filetype",
        "format",
        "sequence",
        "payload",
        "version",
        "bounds",
        "unknown",
    ] {
        let result = delayed_selection_download(&raw, |start, reply| {
            put(reply, "videoformat", 1);
            put(reply, "istrans", if start == 524_288 { 12 } else { 13 });
            if start != 524_288 {
                return;
            }
            match fault {
                "digest" => put(reply, "rawfilemd5", "00000000000000000000000000000000"),
                "no_digest" => {
                    reply.remove("rawfilemd5");
                }
                "size" => put(reply, "rawfilesize", 750_000),
                "control" => put(reply, "isoverload", 1),
                "filetype" => put(reply, "substituteftype", 4),
                "format" => put(reply, "videoformat", 0),
                "sequence" => put(reply, "seq", 1),
                "payload" => reply.get_mut("filedata").unwrap()[99] ^= 1,
                "version" => put(reply, "ver", 1),
                "bounds" => put(reply, "rangeend", 600_000),
                "unknown" => put(reply, "istrans", 14),
                _ => unreachable!(),
            }
        });
        assert!(result.is_err(), "accepted {fault}");
    }
}

// Standalone type-43 normal videos carry an advertised MD5 alongside `strict_size=false`.
// `istrans=12` with explicit type 9, format 1, ver 0, and a verified `rawfilemd5`
// is accepted across single-chunk, all-12, and alternating 12/13 transfers.
#[test]
fn normal_message_video_accepts_type9_istrans_12_and_alternating_12_13() {
    let (_, raw, _, _) = make_selected_video_fixture(650_001, 80_000);
    for mode in ["12_then_13", "13_then_12", "all_12"] {
        let out = normal_selection_download(&raw, true, false, Some(80_000), |start, reply| {
            let control = match (mode, start) {
                ("all_12", _) => 12,
                ("12_then_13", 0 | 524_288) => 12,
                ("13_then_12", 524_288) => 12,
                _ => 13,
            };
            put(reply, "istrans", control);
            put(reply, "videoformat", 1);
        })
        .unwrap_or_else(|e| panic!("mode {mode} failed: {e:#}"));
        assert_eq!(out.bytes, raw);
        assert_eq!(out.md5, hex::encode(md5(&raw)));
        assert_eq!(out.substituted_filetype, Some(9));
        assert_eq!(out.advertised_size_matches, Some(false));
    }

    // Short single-chunk (<= 64 KiB) normal type-43 video with `istrans=12`.
    let (_, short_raw, _, _) = make_selected_video_fixture(32_000, 28_000);
    let short = normal_selection_download(&short_raw, true, false, Some(28_000), |_, reply| {
        put(reply, "istrans", 12);
        put(reply, "videoformat", 1);
    })
    .unwrap();
    assert_eq!(short.bytes, short_raw);
    assert_eq!(short.md5, hex::encode(md5(&short_raw)));
    assert_eq!(short.substituted_filetype, Some(9));
}

#[test]
fn normal_message_video_rejects_invalid_or_strict_istrans_12() {
    let (_, raw, _, _) = make_selected_video_fixture(650_001, 80_000);
    for fault in [
        "strict",
        "zero_expected_bytes",
        "corrupt",
        "changed",
        "missing",
        "wrong_type",
        "wrong_format",
        "wrong_version",
        "first_missing",
        "unmarked",
        "first_shape",
        "bad_range",
    ] {
        let expected_bytes = if fault == "zero_expected_bytes" {
            Some(0)
        } else {
            Some(80_000)
        };
        let out = normal_selection_download(
            &raw,
            true,
            fault == "strict",
            expected_bytes,
            |start, reply| {
                put(
                    reply,
                    "istrans",
                    if start == 0 || start == 524_288 {
                        12
                    } else {
                        13
                    },
                );
                put(reply, "videoformat", 1);
                match (fault, start) {
                    ("corrupt", 524_288) => reply.get_mut("filedata").unwrap()[19] ^= 1,
                    ("changed", 524_288) => {
                        put(reply, "rawfilemd5", "11111111111111111111111111111111")
                    }
                    ("missing", 524_288) | ("first_missing", 0) => {
                        reply.remove("rawfilemd5");
                    }
                    ("wrong_type", 524_288) => put(reply, "substituteftype", 4),
                    ("wrong_format", 524_288) => put(reply, "videoformat", 0),
                    ("wrong_version", 524_288) => put(reply, "ver", 1),
                    ("unmarked", 0) => {
                        reply.remove("istrans");
                    }
                    ("first_shape", 0) => put(reply, "substituteftype", 0),
                    ("bad_range", 524_288) => put(reply, "rangestart", 524_287),
                    _ => {}
                }
            },
        );
        assert!(out.is_err(), "accepted {fault}");
    }

    // Large (> 25 MiB) video transfers remain strict_transfer and reject `istrans=12`.
    let (mut large_desc, _, _, _) =
        make_selected_video_fixture(1, MAX_CDN_TRANSFER_BYTES as u64 + 16);
    large_desc.expected_md5 = Some("1".repeat(32));
    large_desc.strict_size = false;
    let state = DownloadState::new(&large_desc, DownloadRoute::Standard, None).unwrap();
    let mut reply = CdnFields::new();
    put(&mut reply, "istrans", 12);
    put(&mut reply, "substituteftype", 9);
    put(&mut reply, "videoformat", 1);
    put(&mut reply, "ver", 0);
    reply.insert("rawfilemd5".into(), "2".repeat(32).into_bytes());
    let checked = state
        .validate_video_selection_reply(&reply, 512 * 1024 - 1)
        .unwrap();
    assert!(!checked.server_selected);
}
