use super::tests::test_core;
use super::*;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use wechat_protocol::media::{
    CdnClient, CdnConfig, CdnDownloadFailure, CdnDownloadFailureCause, DownloadReceipt,
    MediaDescriptor, MediaQuality,
};
use wechat_protocol::transport::{
    Clock, HttpRequest, HttpResponse, HttpTransport, TransportError, TransportFuture,
};

struct InstantClock(AtomicU64);

impl InstantClock {
    fn new() -> Self {
        Self(AtomicU64::new(0))
    }
}

impl Clock for InstantClock {
    fn unix_time_secs(&self) -> Result<u32> {
        Ok(1_700_000_000)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_000)
    }
    fn monotonic_ms(&self) -> u64 {
        self.0.load(AtomicOrdering::Relaxed)
    }
    fn sleep<'a>(&'a self, duration: Duration) -> TransportFuture<'a, ()> {
        self.0.fetch_add(
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
            AtomicOrdering::Relaxed,
        );
        Box::pin(async {})
    }
}

struct EmptyReplyHttp;

impl HttpTransport for EmptyReplyHttp {
    fn send<'a>(&'a self, _request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: vec![],
            })
        })
    }
}

fn cdn_failure_error(cause: CdnDownloadFailureCause, secret: &str) -> anyhow::Error {
    let client = CdnClient::new(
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
    .unwrap();
    let raw = vec![0x22u8; 140_000];
    let key = vec![0x33u8; 16];
    let prepared = wechat_protocol::media::PreparedUpload::with_material(
        &raw,
        MediaQuality::Video,
        "video.mp4",
        "filehelper",
        &key,
        &"1".repeat(32),
    )
    .unwrap();
    let ct = prepared.encrypted.clone();
    let md5_hex = prepared.md5.clone();
    let descriptor = MediaDescriptor {
        file_id: "3057020100044b3049020100020400000001".into(),
        aes_key: key,
        quality: MediaQuality::Video,
        expected_bytes: Some(70_000),
        expected_md5: None,
        strict_size: false,
        expires_at: None,
    };

    struct FaultHttp {
        cause: CdnDownloadFailureCause,
        ct: Vec<u8>,
        md5_hex: String,
    }
    impl HttpTransport for FaultHttp {
        fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
            let ct = self.ct.clone();
            let md5_hex = self.md5_hex.clone();
            let cause = self.cause;
            Box::pin(async move {
                let req = wechat_protocol::media::unpack_cdn(&request.body)?;
                let start: usize = std::str::from_utf8(&req["rangestart"])?.parse()?;
                let req_end: usize = std::str::from_utf8(&req["rangeend"])?.parse()?;
                let end = req_end.min(ct.len() - 1);
                let seq = req["seq"].clone();
                if start == 65_536 && cause == CdnDownloadFailureCause::ReplyEmpty {
                    return Ok(HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: vec![],
                    });
                }
                if start == 65_536 && cause == CdnDownloadFailureCause::ReplyUnreadable {
                    return Ok(HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: b"\x00\x00\x00\x20bad-tlv".to_vec(),
                    });
                }
                let mut reply = wechat_protocol::media::CdnFields::new();
                for (k, v) in [
                    ("ver", "0".to_string()),
                    ("retcode", "0".to_string()),
                    ("rangestart", start.to_string()),
                    ("rangeend", end.to_string()),
                    ("totalsize", ct.len().to_string()),
                    ("istrans", "13".to_string()),
                    ("videoformat", "1".to_string()),
                    ("backsrcnum", "0".to_string()),
                    ("substituteftype", "9".to_string()),
                ] {
                    reply.insert(k.into(), v.into_bytes());
                }
                reply.insert("seq".into(), seq);
                reply.insert("rawfilemd5".into(), md5_hex.into_bytes());
                reply.insert("filedata".into(), ct[start..=end].to_vec());
                if start == 65_536 {
                    match cause {
                        CdnDownloadFailureCause::VideoSelectionChanged => {
                            reply.insert("istrans".into(), b"0".to_vec());
                        }
                        CdnDownloadFailureCause::TotalSizeChanged => {
                            reply.insert(
                                "totalsize".into(),
                                (ct.len() + 16).to_string().into_bytes(),
                            );
                        }
                        CdnDownloadFailureCause::UnsupportedVideoControl => {
                            reply.insert("backsrcnum".into(), b"3".to_vec());
                        }
                        CdnDownloadFailureCause::ReplyFieldInvalid => {
                            reply.remove("filedata");
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: wechat_protocol::media::pack_cdn(&reply)?,
                })
            })
        }
    }

    let http = FaultHttp { cause, ct, md5_hex };
    let clock = InstantClock::new();
    let err = crate::async_bridge::block_on(client.download_async(&descriptor, &http, &clock))
        .err()
        .expect("fault must fail");
    err.context(secret.to_string())
}

#[test]
fn cdn_download_failure_classifies_and_persists_privacy_safe_diagnostics() {
    let secret = "private-url-key-digest-token";
    let cases = [
        (
            CdnDownloadFailureCause::ReplyEmpty,
            "transport_unavailable",
            "failed",
            true,
            "reply_empty",
        ),
        (
            CdnDownloadFailureCause::ReplyUnreadable,
            "transport_unavailable",
            "failed",
            true,
            "reply_unreadable",
        ),
        (
            CdnDownloadFailureCause::VideoSelectionChanged,
            "media_integrity_failed",
            "failed",
            false,
            "video_selection_changed",
        ),
        (
            CdnDownloadFailureCause::TotalSizeChanged,
            "media_integrity_failed",
            "failed",
            false,
            "total_size_changed",
        ),
        (
            CdnDownloadFailureCause::UnsupportedVideoControl,
            "unsupported_media",
            "unsupported",
            false,
            "unsupported_video_control",
        ),
        (
            CdnDownloadFailureCause::ReplyFieldInvalid,
            "media_processing_failed",
            "failed",
            false,
            "reply_field_invalid",
        ),
    ];

    for (index, (cause, expected_reason, expected_state, expected_retryable, expected_cause)) in
        cases.into_iter().enumerate()
    {
        let (_dir, core) = test_core();
        let id = format!("cdn-diag-{index}");
        let (mut row, created) = core
            .store
            .create_media_job(
                "one",
                &id,
                "download:asset-nested-video",
                &digest(b"asset-nested-video"),
                "download",
                &json!({"assetId": "asset-nested-video", "completedBytes": 65536}),
                b"",
            )
            .unwrap();
        assert!(created);
        row.state = "running".into();
        row.phase = "downloading".into();
        row.attempts = 1;
        core.store.save_media_job("one", &row).unwrap();

        let err = cdn_failure_error(cause, secret);
        assert_eq!(CdnDownloadFailure::find(&err).unwrap().cause, cause);
        assert_eq!(classify_error(&err), expected_reason, "{expected_cause}");
        core.record_media_failure_diagnostics("one", &id, &err)
            .unwrap();
        core.fail_media_job("one", &id, &classify_error(&err))
            .unwrap();

        let saved = core.store.media_job("one", &id).unwrap();
        assert_eq!(saved.error_code.as_deref(), Some(expected_reason));
        assert_eq!(saved.state, expected_state);
        assert_eq!(saved.retryable, expected_retryable);
        let detail = &saved.data["result"]["cdnDownloadFailure"];
        assert_eq!(detail["kind"], "cdn_download_failure");
        assert_eq!(detail["cause"], expected_cause);
        assert_eq!(detail["position"], 65_536);
        assert!(
            !serde_json::to_string(&saved.data).unwrap().contains(secret),
            "opaque error context must never persist into diagnostics"
        );
    }
}

#[test]
fn unreadable_reply_and_transport_errors_without_magic_substrings_are_retryable() {
    // 1. Raw TransportError::Interrupted / Disconnected / Timeout without magic text keywords.
    for variant in [
        TransportError::Interrupted,
        TransportError::Disconnected,
        TransportError::Timeout,
    ] {
        let err = anyhow::Error::new(variant).context("HTTP request failed: body write aborted");
        assert_eq!(classify_error(&err), "transport_unavailable");
    }

    // 2. Specialized error codes wrapping a TransportError retain their specific code.
    let channels_err =
        anyhow::Error::new(TransportError::Interrupted).context("channels_download_failed");
    assert_eq!(classify_error(&channels_err), "channels_download_failed");

    let cancelled_err = anyhow::Error::new(TransportError::Timeout).context("media_cancelled");
    assert_eq!(classify_error(&cancelled_err), "media_cancelled");

    // 3. Direct empty reply on range 0 classifies as retryable transport_unavailable.
    let client = CdnClient::new(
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
    .unwrap();
    let desc = MediaDescriptor {
        file_id: "3057020100044b3049020100020400000001".into(),
        aes_key: vec![0x11u8; 16],
        quality: MediaQuality::Video,
        expected_bytes: Some(128),
        expected_md5: None,
        strict_size: false,
        expires_at: None,
    };
    let clock = InstantClock::new();
    let err = crate::async_bridge::block_on(client.download_async(&desc, &EmptyReplyHttp, &clock))
        .err()
        .expect("empty reply must fail");
    assert_eq!(classify_error(&err), "transport_unavailable");
    let detail = cdn_download_failure(&err).expect("cdnDownloadFailure detail");
    assert_eq!(detail["kind"], "cdn_download_failure");
    assert_eq!(detail["cause"], "reply_empty");
    assert_eq!(detail["position"], 0);

    // 4. An UnreadableCdnReply without CdnDownloadFailure (such as legacy /uploadv3)
    // still exercises is_unreadable_cdn_reply in classify_error -> transport_unavailable.
    let prepared = wechat_protocol::media::PreparedUpload::with_material(
        b"small upload payload",
        MediaQuality::File,
        "sample.bin",
        "filehelper",
        &[0x11u8; 16],
        &"2".repeat(32),
    )
    .unwrap();
    let upload_err =
        crate::async_bridge::block_on(client.upload_async(&prepared, &EmptyReplyHttp, &clock))
            .err()
            .expect("empty upload reply must fail");
    assert!(CdnDownloadFailure::find(&upload_err).is_none());
    assert!(wechat_protocol::media::is_unreadable_cdn_reply(&upload_err));
    assert_eq!(classify_error(&upload_err), "transport_unavailable");
}

#[test]
fn received_video_variant_accepts_zero_substituted_filetype() {
    let receipt = |substituted_filetype| DownloadReceipt {
        byte_length: 1024,
        requested_quality: MediaQuality::Video,
        substituted_filetype,
        picture_format: None,
        md5: "0".repeat(32),
        sha256: "0".repeat(64),
        advertised_size_matches: Some(true),
    };
    for sub in [None, Some(0), Some(4), Some(9)] {
        assert_eq!(
            received_video_variant(
                MediaKind::Video,
                MediaVariant::Normal,
                MediaQuality::Video,
                &receipt(sub),
            ),
            Some(MediaVariant::Normal),
            "sub={sub:?}"
        );
    }
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Normal,
            MediaQuality::Video,
            &receipt(Some(10)),
        ),
        None
    );
    assert_eq!(
        received_video_variant(
            MediaKind::Video,
            MediaVariant::Original,
            MediaQuality::Video,
            &receipt(Some(9)),
        ),
        None
    );
}
