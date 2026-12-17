//! Unit tests for AES-128-ECB CDN and WeCom (`tp_media`) byte-range readers.
//!
//! Ciphertext fixtures below were produced independently with `openssl enc
//! -aes-128-ecb -K 2b7e151628aed2a6abf7158809cf4f3c -nosalt` (NIST SP 800-38A
//! test key) over synthetic non-faststart MP4 containers (`ftyp` + `mdat` +
//! `moov` at EOF), not by this crate's encoder.
use super::*;
use crate::favorites::{FavoriteDownloadDescriptor, FavoriteDownloadKind};
use crate::transport::{
    Clock, HttpMethod, HttpRequest, HttpResponse, HttpTransport, TransportFuture,
};
use std::sync::{Arc, Mutex};

const NIST_AES128_KEY_HEX: &str = "2b7e151628aed2a6abf7158809cf4f3c";

/// 87-byte synthetic non-faststart MP4 (`ftyp` + `mdat` + `moov`) and its
/// independent OpenSSL AES-128-ECB + PKCS#7 ciphertext (96 bytes, pad = 9).
const PLAIN_87_HEX: &str = "000000146674797069736f6d0000020069736f6d0000002b6d6461740714212e3b4855626f7c8996a3b0bdcad7e4f1fe0b1825323f4c596673808d9aa7b4c1000000186d6f6f766d7668645f656f665f6d61726b657221";
const CT_87_HEX: &str = "fe53e566b5cb9e6010757a40bbbda04d5b6f6c4ac4158cd78e37d8e1c642eb96dad5f52726a6a9948ff14cb01fe1e19c21ef26084b162ef7a198284581d6ca05c45f37eb88c12e2bb1f1a345938f460c12caf175bc29007db12cc6f6c463be5d";

/// 80-byte synthetic non-faststart MP4 (exact multiple of 16) and its
/// independent OpenSSL AES-128-ECB + PKCS#7 ciphertext (96 bytes, pad = 16).
const PLAIN_80_HEX: &str = "000000146674797069736f6d0000020069736f6d000000246d646174031425364758697a8b9cadbecfe0f102132435465768798a9bacbdce000000186d6f6f766d7668645f656f665f6d61726b657221";
const CT_80_HEX: &str = "fe53e566b5cb9e6010757a40bbbda04d4d27d4f226b3b95facb15bb37b0d4cca12970e50f111ae399a749a6834a421813efde4c80fdf0996d6b285e665a80b30f53b19722ade780a2632d2bc8263513fa254be88e037ddd9d79fb6411c3f9df8";

/// Blocks for >64 KiB synthetic non-faststart MP4 fixtures, each independently
/// encrypted via `openssl enc -aes-128-ecb -K 2b7e151628aed2a6abf7158809cf4f3c`:
/// `HEAD_32` (`ftyp` + `mdat` header) + `6000 * MDAT_BLOCK_16` + `MOOV_*`.
const HEAD_32_HEX: &str = "000000186674797069736f6d0000020069736f6d6d703431000177086d646174";
const CT_HEAD_32_HEX: &str = "45cf1d04df2e6e7c36b273f2a93e15c58e43477a1b5342b08eafad16f0adfed2";
const MDAT_BLOCK_16_HEX: &str = "101112131415161718191a1b1c1d1e1f";
const CT_MDAT_16_HEX: &str = "c84af0b613435d5d9182801a9bd9320b";
const MOOV_27_HEX: &str = "0000001b6d6f6f766d7668645f6e6f6e6661737473746172742121";
const CT_MOOV_32_HEX: &str = "105a312a64754cf1b7fb32ffbcb291b9f765fae2652bd16f5b75db08d3cb1e1f";
const MOOV_32_HEX: &str = "000000206d6f6f766d7668645f65786163745f3136425f6d756c7469706c6521";
const CT_MOOV_48_PAD16_HEX: &str = "fdad2cb5f527b70b0b68119d6a8f81581a1c26d819ab0f3d5cbf06c70a91a552a254be88e037ddd9d79fb6411c3f9df8";
const LARGE_MDAT_BLOCKS: usize = 6000;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn large_nonfaststart_fixture(exact_16_multiple: bool) -> (Vec<u8>, Vec<u8>) {
    let head = hex(HEAD_32_HEX);
    let ct_head = hex(CT_HEAD_32_HEX);
    let mdat = hex(MDAT_BLOCK_16_HEX);
    let ct_mdat = hex(CT_MDAT_16_HEX);
    let (moov, ct_moov) = if exact_16_multiple {
        (hex(MOOV_32_HEX), hex(CT_MOOV_48_PAD16_HEX))
    } else {
        (hex(MOOV_27_HEX), hex(CT_MOOV_32_HEX))
    };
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

fn test_cdn_client() -> CdnClient {
    CdnClient::new(
        CdnConfig {
            version: 1,
            uin: 10_001,
            auth_key: b"synthetic-auth-key".to_vec(),
            client_version: 0x04010d1a,
            client_os_type: "linux".into(),
            server_ips: vec![Ipv4Addr::new(93, 184, 216, 34)],
            location: None,
            front_id: 0,
        },
        Duration::from_secs(10),
    )
    .unwrap()
}

struct FixedClock(u32);
impl Clock for FixedClock {
    fn unix_time_secs(&self) -> Result<u32> {
        Ok(self.0)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(u64::from(self.0) * 1000)
    }
    fn monotonic_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _duration: Duration) -> TransportFuture<'_, ()> {
        Box::pin(async {})
    }
}

struct ScriptedHttp {
    handler: Box<dyn Fn(HttpRequest) -> Result<HttpResponse> + Send + Sync>,
    ranges: Mutex<Vec<(String, u64, u64)>>,
}

impl ScriptedHttp {
    fn cdn(
        expected_path: &'static str,
        ciphertext: Vec<u8>,
        extra: impl Fn(&CdnFields, u64, u64) -> CdnFields + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            ranges: Mutex::new(Vec::new()),
            handler: Box::new(move |req| {
                assert_eq!(req.method, HttpMethod::Post);
                assert_eq!(req.url.path(), expected_path);
                let fields = unpack_cdn(&req.body)?;
                let seq = integer(&fields, "seq")?;
                let start = u64::try_from(integer(&fields, "rangestart")?)?;
                let req_end = u64::try_from(integer(&fields, "rangeend")?)?;
                let total = ciphertext.len() as u64;
                let end = req_end.min(total - 1);
                let mut reply = extra(&fields, start, end);
                reply
                    .entry("retcode".into())
                    .or_insert_with(|| b"0".to_vec());
                reply.insert("seq".into(), seq.to_string().into_bytes());
                reply.insert("rangestart".into(), start.to_string().into_bytes());
                reply.insert("rangeend".into(), end.to_string().into_bytes());
                reply.insert("totalsize".into(), total.to_string().into_bytes());
                reply.insert(
                    "filedata".into(),
                    ciphertext[start as usize..=end as usize].to_vec(),
                );
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: pack_cdn(&reply)?,
                })
            }),
        })
    }
}

impl HttpTransport for ScriptedHttp {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_, Result<HttpResponse>> {
        if request.method == HttpMethod::Post {
            if let Ok(fields) = unpack_cdn(&request.body) {
                if let (Ok(s), Ok(e)) = (
                    integer(&fields, "rangestart").and_then(|v| Ok(u64::try_from(v)?)),
                    integer(&fields, "rangeend").and_then(|v| Ok(u64::try_from(v)?)),
                ) {
                    self.ranges
                        .lock()
                        .unwrap()
                        .push((request.url.path().to_owned(), s, e));
                }
            }
        }
        let result = (self.handler)(request);
        Box::pin(async move { result })
    }
}

fn video_descriptor(expected_bytes: Option<u64>, strict_size: bool) -> MediaDescriptor {
    MediaDescriptor {
        file_id: "synthetic_video_file_id".into(),
        aes_key: hex(NIST_AES128_KEY_HEX),
        quality: MediaQuality::Video,
        expected_bytes,
        expected_md5: None,
        strict_size,
        expires_at: None,
    }
}

#[tokio::test]
async fn small_nonfaststart_fixtures_probe_in_one_rtt_and_serve_head_without_io() {
    for (plain_hex, ct_hex) in [(PLAIN_87_HEX, CT_87_HEX), (PLAIN_80_HEX, CT_80_HEX)] {
        let plain = hex(plain_hex);
        let ct = hex(ct_hex);
        let http = ScriptedHttp::cdn("/download", ct, |_, _, _| CdnFields::new());
        let client = test_cdn_client();
        let clock = FixedClock(1_700_000_000);
        let desc = video_descriptor(Some(plain.len() as u64), true);

        let probe = client
            .probe_media_range_async(&desc, http.as_ref(), &clock)
            .await
            .unwrap();
        assert_eq!(probe.total_plaintext_bytes, plain.len() as u64);
        assert_eq!(probe.head_bytes, plain);
        assert_eq!(http.ranges.lock().unwrap().len(), 1);

        // Unaligned ranges and EOF moov read require zero additional CDN requests.
        for (start, end) in [
            (0u64, 1u64),
            (4, 19),
            (plain.len() as u64 - 24, plain.len() as u64 - 1),
            (plain.len() as u64 - 1, plain.len() as u64 - 1),
        ] {
            let mut out = Vec::new();
            let written = client
                .stream_media_range_async(
                    &desc,
                    &probe,
                    start,
                    end,
                    http.as_ref(),
                    &clock,
                    &mut out,
                )
                .await
                .unwrap();
            assert_eq!(written, end - start + 1);
            assert_eq!(out, &plain[start as usize..=end as usize]);
        }
        assert_eq!(http.ranges.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn large_nonfaststart_mp4_probes_eof_pad_and_seeks_straight_to_moov() {
    for exact_16_multiple in [false, true] {
        let (plain, ct) = large_nonfaststart_fixture(exact_16_multiple);
        let http = ScriptedHttp::cdn("/download", ct.clone(), |_, _, _| CdnFields::new());
        let client = test_cdn_client();
        let clock = FixedClock(1_700_000_000);
        let desc = video_descriptor(Some(plain.len() as u64), false);

        // Probe without rawfilesize: fetches 0..=65535 + 16-byte EOF block only.
        let probe = client
            .probe_media_range_async(&desc, http.as_ref(), &clock)
            .await
            .unwrap();
        assert_eq!(probe.total_plaintext_bytes, plain.len() as u64);
        assert_eq!(probe.total_ciphertext_bytes, ct.len() as u64);
        assert_eq!(probe.head_bytes.len(), 65_536);
        assert_eq!(&probe.head_bytes[4..8], b"ftyp");
        let probed_ranges = http.ranges.lock().unwrap().clone();
        assert_eq!(
            probed_ranges,
            vec![
                ("/download".into(), 0, 65_535),
                (
                    "/download".into(),
                    ct.len() as u64 - 16,
                    ct.len() as u64 - 1
                ),
            ]
        );

        // Seek straight to EOF moov box (unaligned!) without touching middle mdat.
        let moov_start = (32 + LARGE_MDAT_BLOCKS * 16) as u64;
        let last = plain.len() as u64 - 1;
        for (start, end) in [
            (moov_start, last),
            (moov_start + 3, last - 1),
            (last, last),
            (65_530, 65_555), // Straddles cached 64 KiB head boundary
        ] {
            let mut out = Vec::new();
            let written = client
                .stream_media_range_async(
                    &desc,
                    &probe,
                    start,
                    end,
                    http.as_ref(),
                    &clock,
                    &mut out,
                )
                .await
                .unwrap();
            assert_eq!(written, end - start + 1);
            assert_eq!(out, &plain[start as usize..=end as usize]);
        }

        // Verify the middle of mdat (e.g. offset 80_000) was never requested!
        assert!(
            http.ranges
                .lock()
                .unwrap()
                .iter()
                .all(|(_, s, e)| !(*s <= 80_000 && *e >= 80_000)),
            "seeking to moov must not read middle mdat"
        );
    }
}

#[tokio::test]
async fn server_selected_transcoded_video_uses_rawfilesize_when_present_and_detects_drift() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let plain_len = plain.len() as u64;
    let md5_hex = hex::encode(crate::crypto::md5(&plain));
    let md5_for_server = md5_hex.clone();
    let drift_md5 = Arc::new(Mutex::new(false));
    let drift_flag = drift_md5.clone();

    let http = ScriptedHttp::cdn("/download", ct, move |_, _, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        f.insert("istrans".into(), b"13".to_vec());
        f.insert("videoformat".into(), b"1".to_vec());
        f.insert("substituteftype".into(), b"9".to_vec());
        f.insert("rawfilesize".into(), plain_len.to_string().into_bytes());
        let digest = if *drift_flag.lock().unwrap() {
            "00000000000000000000000000000000"
        } else {
            md5_for_server.as_str()
        };
        f.insert("rawfilemd5".into(), digest.as_bytes().to_vec());
        f
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    // Advertised XML size differs from transcoded reply (common on WeChat video transcode).
    let desc = video_descriptor(Some(plain_len - 12_345), false);

    let probe = client
        .probe_media_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap();
    assert!(probe.server_selected);
    assert_eq!(probe.substituted_filetype, Some(9));
    assert_eq!(probe.server_md5.as_deref(), Some(md5_hex.as_str()));
    assert_eq!(probe.total_plaintext_bytes, plain_len);
    // Because rawfilesize was present, probe needed only 1 RTT!
    assert_eq!(http.ranges.lock().unwrap().len(), 1);

    // Mid-stream variant drift (different rawfilemd5) must fail closed.
    *drift_md5.lock().unwrap() = true;
    let mut out = Vec::new();
    let err = client
        .stream_media_range_async(
            &desc,
            &probe,
            80_000,
            80_511,
            http.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("representation changed"),
        "unexpected error: {err:#}"
    );
}

#[tokio::test]
async fn favorites_downloadstorage_streams_unaligned_mid_and_eof_ranges() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let http = ScriptedHttp::cdn("/downloadstorage", ct, |fields, _, _| {
        assert_eq!(
            fields.get("apptype").map(Vec::as_slice),
            Some(b"10".as_slice())
        );
        assert_eq!(
            fields.get("filetype").map(Vec::as_slice),
            Some(b"10002".as_slice())
        );
        CdnFields::new()
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let desc = FavoriteDownloadDescriptor {
        file_id: "fav_video_file_id".into(),
        aes_key: hex(NIST_AES128_KEY_HEX),
        file_key: "0123456789abcdef0123456789abcdef".into(),
        kind: FavoriteDownloadKind::Video,
        thumbnail: false,
        expected_bytes: Some(plain.len() as u64),
        expected_md5: None,
    };

    let probe = client
        .probe_favorite_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap();
    assert_eq!(probe.total_plaintext_bytes, plain.len() as u64);

    let moov_start = (32 + LARGE_MDAT_BLOCKS * 16) as u64;
    let mut out = Vec::new();
    client
        .stream_favorite_range_async(
            &desc,
            &probe,
            moov_start + 1,
            plain.len() as u64 - 1,
            http.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap();
    assert_eq!(out, &plain[(moov_start + 1) as usize..]);
}

#[tokio::test]
async fn http_400_with_expired_cdn_tlv_maps_to_service_rejected_not_range_unsupported() {
    let http = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(|req| {
            let fields = unpack_cdn(&req.body)?;
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"0".to_vec());
            reply.insert("seq".into(), fields["seq"].clone());
            reply.insert("retcode".into(), b"-5103017".to_vec());
            reply.insert("existflag".into(), b"0".to_vec());
            Ok(HttpResponse {
                status: 400,
                headers: vec![("x-retcode".into(), "-5103017".into())],
                body: pack_cdn(&reply)?,
            })
        }),
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let desc = video_descriptor(Some(1024), false);

    let err = client
        .probe_media_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(RangeUnsupported::find(&err).is_none());
    let rejected = crate::ServiceRejected::find(&err).expect("expected ServiceRejected");
    assert_eq!(rejected.code, -5_103_017);
}

#[tokio::test]
async fn eof_range_rejection_raises_range_unsupported_for_fallback() {
    let (_, ct) = large_nonfaststart_fixture(false);
    let http = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(move |req| {
            let fields = unpack_cdn(&req.body)?;
            let seq = integer(&fields, "seq")?;
            let start = u64::try_from(integer(&fields, "rangestart")?)?;
            let mut reply = CdnFields::new();
            reply.insert("seq".into(), seq.to_string().into_bytes());
            if start > 0 {
                // Simulate a carrier rejecting out-of-order range probes.
                reply.insert("retcode".into(), b"-99999".to_vec());
            } else {
                reply.insert("retcode".into(), b"0".to_vec());
                reply.insert("rangestart".into(), b"0".to_vec());
                reply.insert("rangeend".into(), b"65535".to_vec());
                reply.insert("totalsize".into(), ct.len().to_string().into_bytes());
                reply.insert("filedata".into(), ct[..65_536].to_vec());
            }
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        }),
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let desc = video_descriptor(None, false);

    let err = client
        .probe_media_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_some(),
        "expected RangeUnsupported: {err:#}"
    );
}

#[tokio::test]
async fn tp_media_range_streams_206_and_signals_range_unsupported_on_200() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let ct_for_206 = ct.clone();
    let http_206 = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(move |req| {
            assert_eq!(req.method, HttpMethod::Get);
            let range = req
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                .map(|(_, v)| v.as_str())
                .unwrap();
            let (s, e) = range
                .strip_prefix("bytes=")
                .unwrap()
                .split_once('-')
                .unwrap();
            let start: usize = s.parse().unwrap();
            let end: usize = e.parse::<usize>().unwrap().min(ct_for_206.len() - 1);
            Ok(HttpResponse {
                status: 206,
                headers: vec![(
                    "content-range".into(),
                    format!("bytes {start}-{end}/{}", ct_for_206.len()),
                )],
                body: ct_for_206[start..=end].to_vec(),
            })
        }),
    });
    let clock = FixedClock(1_700_000_000);
    let desc = TpMediaDescriptor {
        url: "https://wwfile.work.weixin.qq.com/wwfile/synthetic-video".into(),
        auth_key: "synthetic-tp-auth".into(),
        aes_key: hex(NIST_AES128_KEY_HEX),
        quality: MediaQuality::Video,
        expected_bytes: Some(plain.len() as u64),
        expected_md5: None,
        strict_size: true,
        expires_at: None,
    };

    let probe = probe_tp_media_range_async(&desc, http_206.as_ref(), &clock)
        .await
        .unwrap();
    assert_eq!(probe.total_plaintext_bytes, plain.len() as u64);

    let moov_start = (32 + LARGE_MDAT_BLOCKS * 16) as u64;
    let mut out = Vec::new();
    stream_tp_media_range_async(
        &desc,
        &probe,
        moov_start,
        plain.len() as u64 - 1,
        http_206.as_ref(),
        &clock,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(out, &plain[moov_start as usize..]);

    // 200 OK ignoring Range on a large object returns RangeUnsupported.
    let http_200 = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(|_| {
            Err(anyhow::Error::new(
                crate::transport::TransportError::ResponseTooLarge,
            ))
        }),
    });
    let err = probe_tp_media_range_async(&desc, http_200.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_some(),
        "expected RangeUnsupported: {err:#}"
    );
}

#[tokio::test]
async fn chunk_omitting_optional_metadata_succeeds_while_conflict_is_rejected() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let md5_a = "0123456789abcdef0123456789abcdef";
    let md5_b = "fedcba9876543210fedcba9876543210";
    let ct_omit = ct.clone();
    let http_omit = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(move |req| {
            let fields = unpack_cdn(&req.body)?;
            let seq = integer(&fields, "seq")?;
            let start = u64::try_from(integer(&fields, "rangestart")?)?;
            let end = u64::try_from(integer(&fields, "rangeend")?)?.min(ct_omit.len() as u64 - 1);
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"1".to_vec());
            reply.insert("seq".into(), seq.to_string().into_bytes());
            reply.insert("retcode".into(), b"0".to_vec());
            reply.insert("rangestart".into(), start.to_string().into_bytes());
            reply.insert("rangeend".into(), end.to_string().into_bytes());
            reply.insert("totalsize".into(), ct_omit.len().to_string().into_bytes());
            if start == 0 {
                reply.insert("rawfilemd5".into(), md5_a.as_bytes().to_vec());
                reply.insert("substituteftype".into(), b"4".to_vec());
            }
            reply.insert(
                "filedata".into(),
                ct_omit[start as usize..=end as usize].to_vec(),
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        }),
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let desc = MediaDescriptor {
        file_id: "meta-omit-vid".into(),
        aes_key: hex(NIST_AES128_KEY_HEX),
        quality: MediaQuality::Video,
        expected_bytes: Some(plain.len() as u64),
        expected_md5: None,
        strict_size: false,
        expires_at: None,
    };
    let probe = client
        .probe_media_range_async(&desc, http_omit.as_ref(), &clock)
        .await
        .unwrap();
    assert_eq!(probe.server_md5.as_deref(), Some(md5_a));
    assert_eq!(probe.substituted_filetype, Some(4));

    let moov_start = (32 + LARGE_MDAT_BLOCKS * 16) as u64;
    let mut out = Vec::new();
    client
        .stream_media_range_async(
            &desc,
            &probe,
            moov_start,
            plain.len() as u64 - 1,
            http_omit.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap();
    assert_eq!(out, &plain[moov_start as usize..]);

    // A later chunk carrying a conflicting rawfilemd5 is still rejected.
    let ct_conflict = ct.clone();
    let http_conflict = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(move |req| {
            let fields = unpack_cdn(&req.body)?;
            let seq = integer(&fields, "seq")?;
            let start = u64::try_from(integer(&fields, "rangestart")?)?;
            let end =
                u64::try_from(integer(&fields, "rangeend")?)?.min(ct_conflict.len() as u64 - 1);
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"1".to_vec());
            reply.insert("seq".into(), seq.to_string().into_bytes());
            reply.insert("retcode".into(), b"0".to_vec());
            reply.insert("rangestart".into(), start.to_string().into_bytes());
            reply.insert("rangeend".into(), end.to_string().into_bytes());
            reply.insert(
                "totalsize".into(),
                ct_conflict.len().to_string().into_bytes(),
            );
            reply.insert("rawfilemd5".into(), md5_b.as_bytes().to_vec());
            reply.insert(
                "filedata".into(),
                ct_conflict[start as usize..=end as usize].to_vec(),
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        }),
    });
    let mut conflict_out = Vec::new();
    let err = client
        .stream_media_range_async(
            &desc,
            &probe,
            moov_start,
            plain.len() as u64 - 1,
            http_conflict.as_ref(),
            &clock,
            &mut conflict_out,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("CDN representation changed during transfer"),
        "got {err:#}"
    );
}

#[tokio::test]
async fn http_400_packed_retcode_applies_only_to_download_paths() {
    let mut expired = CdnFields::new();
    expired.insert("ver".into(), b"1".to_vec());
    expired.insert("retcode".into(), b"-5103017".to_vec());
    let body = pack_cdn(&expired).unwrap();
    let body_clone = body.clone();
    let http = Arc::new(ScriptedHttp {
        ranges: Mutex::new(Vec::new()),
        handler: Box::new(move |_| {
            Ok(HttpResponse {
                status: 400,
                headers: vec![],
                body: body_clone.clone(),
            })
        }),
    });
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let mut session = client.async_session(http.as_ref(), &clock);
    let mut req = CdnFields::new();
    req.insert("seq".into(), b"1".to_vec());
    let dl = session.post("/download", &req, || Ok(())).await.unwrap();
    assert_eq!(integer(&dl, "retcode").unwrap(), -5_103_017);

    let ul_err = session
        .post("/uploadv3", &req, || Ok(()))
        .await
        .unwrap_err();
    assert_eq!(
        crate::CdnHttpStatus::find(&ul_err).map(|s| s.status),
        Some(400)
    );
}

/// Build a ~448 KiB synthetic fixture from independent OpenSSL AES-128-ECB
/// vectors where every 64 KiB slice has a distinct prefix pattern so out-of-
/// order reassembly bugs fail byte comparison immediately.
fn multi_slice_openssl_fixture(slices: usize) -> (Vec<u8>, Vec<u8>) {
    let head = hex(HEAD_32_HEX);
    let ct_head = hex(CT_HEAD_32_HEX);
    let mdat = hex(MDAT_BLOCK_16_HEX);
    let ct_mdat = hex(CT_MDAT_16_HEX);
    let moov = hex(MOOV_27_HEX);
    let ct_moov = hex(CT_MOOV_32_HEX);
    let mut plain = Vec::new();
    let mut ct = Vec::new();
    for slice_idx in 0..slices {
        let head_reps = slice_idx + 1;
        for _ in 0..head_reps {
            plain.extend_from_slice(&head);
            ct.extend_from_slice(&ct_head);
        }
        let remaining_blocks = (65_536 - head_reps * head.len()) / 16;
        for _ in 0..remaining_blocks {
            plain.extend_from_slice(&mdat);
            ct.extend_from_slice(&ct_mdat);
        }
    }
    plain.extend_from_slice(&moov);
    ct.extend_from_slice(&ct_moov);
    (plain, ct)
}

struct PipelinedCdnHttp {
    ct: Vec<u8>,
    max_chunk_bytes: Option<usize>,
    in_flight: std::sync::atomic::AtomicUsize,
    peak_in_flight: std::sync::atomic::AtomicUsize,
    total_posts: std::sync::atomic::AtomicUsize,
}

impl HttpTransport for PipelinedCdnHttp {
    fn send(&self, request: HttpRequest) -> TransportFuture<'_, Result<HttpResponse>> {
        Box::pin(async move {
            use std::sync::atomic::Ordering;
            let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak_in_flight.fetch_max(cur, Ordering::SeqCst);
            self.total_posts.fetch_add(1, Ordering::SeqCst);

            let fields = unpack_cdn(&request.body)?;
            let seq = integer(&fields, "seq")?;
            let start = usize::try_from(integer(&fields, "rangestart")?)?;
            let req_end = usize::try_from(integer(&fields, "rangeend")?)?;
            // Delay earlier slices slightly longer than later ones to force
            // out-of-order completion while all 4 workers are in flight.
            let slice_num = start / 65_536;
            let delay_ms = 40u64.saturating_sub((slice_num as u64 % 4) * 8);
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);

            let mut end = req_end.min(self.ct.len() - 1);
            if let Some(cap) = self.max_chunk_bytes {
                end = end.min(start + cap - 1);
            }
            let mut reply = CdnFields::new();
            reply.insert("ver".into(), b"1".to_vec());
            reply.insert("seq".into(), seq.to_string().into_bytes());
            reply.insert("retcode".into(), b"0".to_vec());
            reply.insert("rangestart".into(), start.to_string().into_bytes());
            reply.insert("rangeend".into(), end.to_string().into_bytes());
            reply.insert("totalsize".into(), self.ct.len().to_string().into_bytes());
            reply.insert("filedata".into(), self.ct[start..=end].to_vec());
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: pack_cdn(&reply)?,
            })
        })
    }
}

#[tokio::test]
async fn stream_media_and_favorite_ranges_pipeline_concurrently_in_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (plain, ct) = multi_slice_openssl_fixture(7);
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);

    // 1. Chat `/download` video (<= 25 MiB, 64 KiB slices) runs 4 concurrent POSTs.
    let http = Arc::new(PipelinedCdnHttp {
        ct: ct.clone(),
        max_chunk_bytes: None,
        in_flight: AtomicUsize::new(0),
        peak_in_flight: AtomicUsize::new(0),
        total_posts: AtomicUsize::new(0),
    });
    let desc = video_descriptor(Some(plain.len() as u64), true);
    let probe = client
        .probe_media_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap();
    http.peak_in_flight.store(0, Ordering::SeqCst);
    let mut out = Vec::new();
    let written = client
        .stream_media_range_async(
            &desc,
            &probe,
            0,
            plain.len() as u64 - 1,
            http.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap();
    assert_eq!(written, plain.len() as u64);
    assert_eq!(out, plain);
    assert_eq!(
        http.peak_in_flight.load(Ordering::SeqCst),
        CDN_DOWNLOAD_CONCURRENCY,
        "expected full 4-way pipeline concurrency on /download range streaming"
    );

    // 2. Non-strict short-chunk reply cleanly falls back to sequential and finishes intact.
    let short_http = Arc::new(PipelinedCdnHttp {
        ct: ct.clone(),
        max_chunk_bytes: Some(32 * 1024),
        in_flight: AtomicUsize::new(0),
        peak_in_flight: AtomicUsize::new(0),
        total_posts: AtomicUsize::new(0),
    });
    let mut short_out = Vec::new();
    client
        .stream_media_range_async(
            &desc,
            &probe,
            65_536,
            plain.len() as u64 - 1,
            short_http.as_ref(),
            &clock,
            &mut short_out,
        )
        .await
        .unwrap();
    assert_eq!(short_out, &plain[65_536..]);

    // 3. Favorites `/downloadstorage` uses 256 KiB chunks for video: a 1.25 MiB
    //    fixture spans >4 chunks past the 64 KiB head and fills all 4 slots.
    let (fav_plain, fav_ct) = multi_slice_openssl_fixture(20);
    let fav_http = Arc::new(PipelinedCdnHttp {
        ct: fav_ct,
        max_chunk_bytes: None,
        in_flight: AtomicUsize::new(0),
        peak_in_flight: AtomicUsize::new(0),
        total_posts: AtomicUsize::new(0),
    });
    let fav_desc = FavoriteDownloadDescriptor {
        file_id: "fav-pipe-vid".into(),
        file_key: "fav-pipe-key".into(),
        aes_key: hex(NIST_AES128_KEY_HEX),
        kind: FavoriteDownloadKind::Video,
        thumbnail: false,
        expected_bytes: Some(fav_plain.len() as u64),
        expected_md5: None,
    };
    let fav_probe = client
        .probe_favorite_range_async(&fav_desc, fav_http.as_ref(), &clock)
        .await
        .unwrap();
    fav_http.peak_in_flight.store(0, Ordering::SeqCst);
    let mut fav_out = Vec::new();
    client
        .stream_favorite_range_async(
            &fav_desc,
            &fav_probe,
            0,
            fav_plain.len() as u64 - 1,
            fav_http.as_ref(),
            &clock,
            &mut fav_out,
        )
        .await
        .unwrap();
    assert_eq!(fav_out, fav_plain);
    assert_eq!(
        fav_http.peak_in_flight.load(Ordering::SeqCst),
        CDN_DOWNLOAD_CONCURRENCY,
        "expected full 4-way pipeline concurrency on /downloadstorage range streaming"
    );
}

#[tokio::test]
async fn stream_media_range_unaligned_start_and_mid_pipeline_error_fail_closed() {
    use std::sync::atomic::AtomicUsize;
    let (plain, ct) = multi_slice_openssl_fixture(7);
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);
    let desc = video_descriptor(Some(plain.len() as u64), true);

    // 1. Unaligned start past the 64 KiB head slice streams accurately across 4-way pipeline.
    let http = Arc::new(PipelinedCdnHttp {
        ct: ct.clone(),
        max_chunk_bytes: None,
        in_flight: AtomicUsize::new(0),
        peak_in_flight: AtomicUsize::new(0),
        total_posts: AtomicUsize::new(0),
    });
    let probe = client
        .probe_media_range_async(&desc, http.as_ref(), &clock)
        .await
        .unwrap();
    let start = 65_536u64 + 7;
    let end = 65_536u64 * 5 + 13;
    let mut unaligned_out = Vec::new();
    let written = client
        .stream_media_range_async(
            &desc,
            &probe,
            start,
            end,
            http.as_ref(),
            &clock,
            &mut unaligned_out,
        )
        .await
        .unwrap();
    assert_eq!(written, end - start + 1);
    assert_eq!(unaligned_out, &plain[start as usize..=end as usize]);

    // 2. Mid-pipeline error on slice 2 while slices 3 and 4 succeed faster: only slice 1 is
    //    written and nothing past the failing slice is ever emitted.
    struct MidFailHttp {
        ct: Vec<u8>,
        fail_offset: usize,
    }
    impl HttpTransport for MidFailHttp {
        fn send(&self, request: HttpRequest) -> TransportFuture<'_, Result<HttpResponse>> {
            Box::pin(async move {
                let fields = unpack_cdn(&request.body)?;
                let seq = integer(&fields, "seq")?;
                let start = usize::try_from(integer(&fields, "rangestart")?)?;
                let req_end = usize::try_from(integer(&fields, "rangeend")?)?;
                let delay_ms = if start == self.fail_offset {
                    35
                } else if start < self.fail_offset {
                    15
                } else {
                    2
                };
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                let mut reply = CdnFields::new();
                reply.insert("ver".into(), b"1".to_vec());
                reply.insert("seq".into(), seq.to_string().into_bytes());
                if start == self.fail_offset {
                    reply.insert("retcode".into(), b"-99999".to_vec());
                } else {
                    let end = req_end.min(self.ct.len() - 1);
                    reply.insert("retcode".into(), b"0".to_vec());
                    reply.insert("rangestart".into(), start.to_string().into_bytes());
                    reply.insert("rangeend".into(), end.to_string().into_bytes());
                    reply.insert("totalsize".into(), self.ct.len().to_string().into_bytes());
                    reply.insert("filedata".into(), self.ct[start..=end].to_vec());
                }
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: pack_cdn(&reply)?,
                })
            })
        }
    }

    let mid_fail = MidFailHttp {
        ct,
        fail_offset: 65_536 * 2,
    };
    let mut partial_out = Vec::new();
    let err = client
        .stream_media_range_async(
            &desc,
            &probe,
            65_536,
            65_536 * 5 - 1,
            &mid_fail,
            &clock,
            &mut partial_out,
        )
        .await
        .unwrap_err();
    assert!(RangeUnsupported::find(&err).is_some(), "got {err:#}");
    assert_eq!(partial_out, &plain[65_536..65_536 * 2]);
}

#[tokio::test]
async fn type9_video_range_probe_and_stream_handle_istrans_12_and_13_transitions() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let plain_len = plain.len() as u64;
    let md5_hex = hex::encode(crate::crypto::md5(&plain));
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);

    // 1. Range 0 carries `istrans=12` (with or without `rawfilesize`), EOF and
    // streamed chunks alternate `12` and `13`, for both forwarded (expected_md5=None)
    // and standalone type-43 (expected_md5=Some) normal videos.
    for (include_rawfilesize, expected_md5) in [
        (true, None),
        (false, None),
        (true, Some("1".repeat(32))),
        (false, Some("1".repeat(32))),
    ] {
        let md5_server = md5_hex.clone();
        let http = ScriptedHttp::cdn("/download", ct.clone(), move |_, start, _| {
            let mut f = CdnFields::new();
            f.insert("ver".into(), b"0".to_vec());
            let istrans = if start == 0 || start == 65_536 * 2 {
                b"12".to_vec()
            } else {
                b"13".to_vec()
            };
            f.insert("istrans".into(), istrans);
            f.insert("videoformat".into(), b"1".to_vec());
            f.insert("substituteftype".into(), b"9".to_vec());
            if include_rawfilesize {
                f.insert("rawfilesize".into(), plain_len.to_string().into_bytes());
            }
            f.insert("rawfilemd5".into(), md5_server.as_bytes().to_vec());
            f
        });
        let mut desc = video_descriptor(Some(plain_len - 12_345), false);
        desc.expected_md5 = expected_md5;

        let probe = client
            .probe_media_range_async(&desc, http.as_ref(), &clock)
            .await
            .unwrap();
        assert!(probe.server_selected);
        assert_eq!(probe.substituted_filetype, Some(9));
        assert_eq!(probe.server_md5.as_deref(), Some(md5_hex.as_str()));
        assert_eq!(probe.total_plaintext_bytes, plain_len);
        assert_eq!(
            http.ranges.lock().unwrap().len(),
            if include_rawfilesize { 1 } else { 2 }
        );

        let mut streamed = Vec::new();
        let start = 65_536u64 + 7;
        let end = plain_len - 1;
        let written = client
            .stream_media_range_async(
                &desc,
                &probe,
                start,
                end,
                http.as_ref(),
                &clock,
                &mut streamed,
            )
            .await
            .unwrap();
        assert_eq!(written, end - start + 1);
        assert_eq!(streamed, &plain[start as usize..=end as usize]);
    }
}

#[tokio::test]
async fn type9_video_range_rejects_invalid_strict_and_mismatched_istrans_12() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let plain_len = plain.len() as u64;
    let md5_hex = hex::encode(crate::crypto::md5(&plain));
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);

    // 1. Negative checks: `istrans=12` must fail closed without `substituteftype=9`,
    // without `rawfilemd5`, on strict_size descriptors, or on mid-stream digest drift.
    for fault in ["wrong_sub", "no_digest", "strict", "drift_digest"] {
        let md5_server = md5_hex.clone();
        let http = ScriptedHttp::cdn("/download", ct.clone(), move |_, start, _| {
            let mut f = CdnFields::new();
            f.insert("ver".into(), b"0".to_vec());
            f.insert("istrans".into(), b"12".to_vec());
            f.insert("videoformat".into(), b"1".to_vec());
            let sub = if fault == "wrong_sub" { "4" } else { "9" };
            f.insert("substituteftype".into(), sub.as_bytes().to_vec());
            f.insert("rawfilesize".into(), plain_len.to_string().into_bytes());
            if fault != "no_digest" {
                let digest = if fault == "drift_digest" && start > 0 {
                    "00000000000000000000000000000000"
                } else {
                    md5_server.as_str()
                };
                f.insert("rawfilemd5".into(), digest.as_bytes().to_vec());
            }
            f
        });
        let desc = video_descriptor(Some(plain_len - 12_345), fault == "strict");
        let probe_res = client
            .probe_media_range_async(&desc, http.as_ref(), &clock)
            .await;
        if fault == "drift_digest" {
            let probe = probe_res.unwrap();
            let mut out = Vec::new();
            let err = client
                .stream_media_range_async(
                    &desc,
                    &probe,
                    80_000,
                    80_511,
                    http.as_ref(),
                    &clock,
                    &mut out,
                )
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("representation changed"),
                "unexpected error for {fault}: {err:#}"
            );
        } else {
            assert!(probe_res.is_err(), "probe unexpectedly accepted {fault}");
        }
    }

    // 3. Large (> 25 MiB) video descriptors stay strict_transfer and reject `istrans=12`.
    let md5_large = md5_hex.clone();
    let http_large = ScriptedHttp::cdn("/download", ct.clone(), move |_, _, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        f.insert("istrans".into(), b"12".to_vec());
        f.insert("videoformat".into(), b"1".to_vec());
        f.insert("substituteftype".into(), b"9".to_vec());
        f.insert("rawfilesize".into(), plain_len.to_string().into_bytes());
        f.insert("rawfilemd5".into(), md5_large.as_bytes().to_vec());
        f
    });
    let mut large_desc = video_descriptor(Some(MAX_CDN_TRANSFER_BYTES as u64 + 16), false);
    large_desc.expected_md5 = Some("1".repeat(32));
    let err = client
        .probe_media_range_async(&large_desc, http_large.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("Unsupported large-video download control"),
        "expected strict large_video rejection of istrans=12, got: {err:#}"
    );

    // 4. Mismatched `rawfilesize` on EOF probe or streamed chunk fails closed.
    let md5_eof = md5_hex.clone();
    let http_bad_eof_size = ScriptedHttp::cdn("/download", ct.clone(), move |_, start, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        f.insert("istrans".into(), b"12".to_vec());
        f.insert("videoformat".into(), b"1".to_vec());
        f.insert("substituteftype".into(), b"9".to_vec());
        f.insert("rawfilemd5".into(), md5_eof.as_bytes().to_vec());
        if start > 0 {
            f.insert(
                "rawfilesize".into(),
                (plain_len - 16).to_string().into_bytes(),
            );
        }
        f
    });
    let desc = video_descriptor(Some(plain_len - 12_345), false);
    let err = client
        .probe_media_range_async(&desc, http_bad_eof_size.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Invalid video response size"),
        "unexpected EOF size error: {err:#}"
    );

    let md5_stream = md5_hex.clone();
    let http_bad_stream_size = ScriptedHttp::cdn("/download", ct.clone(), move |_, start, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        f.insert("istrans".into(), b"12".to_vec());
        f.insert("videoformat".into(), b"1".to_vec());
        f.insert("substituteftype".into(), b"9".to_vec());
        f.insert("rawfilemd5".into(), md5_stream.as_bytes().to_vec());
        let reported = if start == 0 {
            plain_len
        } else {
            plain_len - 16
        };
        f.insert("rawfilesize".into(), reported.to_string().into_bytes());
        f
    });
    let probe = client
        .probe_media_range_async(&desc, http_bad_stream_size.as_ref(), &clock)
        .await
        .unwrap();
    let mut out = Vec::new();
    let err = client
        .stream_media_range_async(
            &desc,
            &probe,
            80_000,
            80_511,
            http_bad_stream_size.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Invalid video response size"),
        "unexpected stream size error: {err:#}"
    );
}

#[tokio::test]
async fn delayed_type9_selection_after_unmarked_range_zero_signals_range_unsupported() {
    let (plain, ct) = large_nonfaststart_fixture(false);
    let plain_len = plain.len() as u64;
    let md5_hex = hex::encode(crate::crypto::md5(&plain));
    let client = test_cdn_client();
    let clock = FixedClock(1_700_000_000);

    // 1. Unmarked range 0 followed by type-9 selected EOF probe returns RangeUnsupported
    // so video streaming falls back to the full MD5-verified sequential download.
    let md5_eof = md5_hex.clone();
    let http_eof = ScriptedHttp::cdn("/download", ct.clone(), move |_, start, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        if start > 0 {
            f.insert("istrans".into(), b"13".to_vec());
            f.insert("videoformat".into(), b"1".to_vec());
            f.insert("substituteftype".into(), b"9".to_vec());
            f.insert("rawfilemd5".into(), md5_eof.as_bytes().to_vec());
        }
        f
    });
    let forwarded = video_descriptor(Some(plain_len - 12_345), false);
    let err = client
        .probe_media_range_async(&forwarded, http_eof.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_some(),
        "expected RangeUnsupported fallback, got: {err:#}"
    );

    // 2. When expected_md5 is present (type-43), unmarked range 0 -> type-9 EOF still
    // fails as representation drift rather than falling back as delayed selection.
    let mut bound = forwarded.clone();
    bound.expected_md5 = Some("1".repeat(32));
    let err = client
        .probe_media_range_async(&bound, http_eof.as_ref(), &clock)
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_none(),
        "unexpected fallback: {err:#}"
    );
    assert!(
        err.to_string().contains("representation changed"),
        "unexpected error: {err:#}"
    );

    // 3. Unmarked probe (expected_bytes=None) followed by type-9 streamed chunk also
    // returns RangeUnsupported for full verified fallback.
    let md5_chunk = md5_hex.clone();
    let ct_len = ct.len() as u64;
    let http_stream = ScriptedHttp::cdn("/download", ct, move |_, start, _| {
        let mut f = CdnFields::new();
        f.insert("ver".into(), b"0".to_vec());
        if start > 0 && start < ct_len - 16 {
            f.insert("istrans".into(), b"12".to_vec());
            f.insert("videoformat".into(), b"1".to_vec());
            f.insert("substituteftype".into(), b"9".to_vec());
            f.insert("rawfilemd5".into(), md5_chunk.as_bytes().to_vec());
        }
        f
    });
    let unsized_forwarded = video_descriptor(None, false);
    let probe = client
        .probe_media_range_async(&unsized_forwarded, http_stream.as_ref(), &clock)
        .await
        .unwrap();
    assert!(!probe.server_selected);
    let mut out = Vec::new();
    let err = client
        .stream_media_range_async(
            &unsized_forwarded,
            &probe,
            80_000,
            80_511,
            http_stream.as_ref(),
            &clock,
            &mut out,
        )
        .await
        .unwrap_err();
    assert!(
        RangeUnsupported::find(&err).is_some(),
        "expected RangeUnsupported fallback on streamed chunk, got: {err:#}"
    );
}
