use super::*;
use std::sync::Arc;
use wechat_media::channels::CHANNELS_PREFIX_BYTES;

fn media(url: &str, token: &str, key: u64, size: Option<u64>) -> crate::ChannelsMedia {
    crate::ChannelsMedia::for_tests(url, token, key, size)
}

/// Minimal ISO/IEC 14496-12 MP4 header fixture (24-byte `ftyp` with `isom` brand,
/// 16-byte `moov`, and `mdat` box header), written directly from the ISOBMFF box
/// layout rather than produced by an encoder in this repository.
fn sample_mp4(total_len: usize) -> Vec<u8> {
    assert!(total_len >= 64);
    let mdat_size = (total_len - 40) as u32;
    let mut plain = Vec::with_capacity(total_len);
    plain.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0x00, 0x00, 0x02,
        0x00, b'i', b's', b'o', b'm', b'm', b'p', b'4', b'1',
    ]);
    plain.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x10, b'm', b'o', b'o', b'v', 0x00, 0x00, 0x00, 0x08, b'm', b'v', b'h',
        b'd',
    ]);
    plain.extend_from_slice(&mdat_size.to_be_bytes());
    plain.extend_from_slice(b"mdat");
    let body_len = total_len - plain.len();
    plain.extend((0..body_len).map(|i| ((i * 31 + 7) % 251) as u8));
    assert_eq!(plain.len(), total_len);
    plain
}

#[derive(Default)]
struct CollectRangeSink {
    head: Option<ChannelsRangeHead>,
    bytes: Vec<u8>,
    chunk_sizes: Vec<usize>,
}

impl ChannelsRangeSink for CollectRangeSink {
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>> {
        assert!(self.head.is_none(), "head called more than once");
        self.head = Some(head);
        Box::pin(std::future::ready(Ok(())))
    }

    fn chunk<'a>(&'a mut self, bytes: Vec<u8>) -> TransportFuture<'a, Result<()>> {
        self.chunk_sizes.push(bytes.len());
        self.bytes.extend_from_slice(&bytes);
        Box::pin(std::future::ready(Ok(())))
    }
}

#[test]
fn download_address_appends_the_token_and_moves_to_the_video_host() {
    let url = channels_video_url(&media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a%2Bb&idx=1",
        "&token=t%3D1&web=1",
        1,
        None,
    ))
    .unwrap();
    assert_eq!(
        url.as_str(),
        "https://finder.video.qq.com/251/20302/stodownload?encfilekey=a%2Bb&idx=1&token=t%3D1&web=1"
    );
    for bad in [
        "http://example.invalid/251/stodownload?x=1",
        "http://wxapp.tc.qq.com:8080/x",
        "http://user@wxapp.tc.qq.com/x",
        "ftp://wxapp.tc.qq.com/x",
        "not a url",
    ] {
        assert!(
            channels_video_url(&media(bad, "", 1, None)).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn parse_content_range_handles_rfc_9110_examples_and_rejects_malformed_values() {
    // Literal RFC 9110 Section 14.4 byte-range wire strings.
    assert_eq!(
        parse_content_range("bytes 0-65535/700000000"),
        Some((0, 65535, Some(700_000_000)))
    );
    assert_eq!(
        parse_content_range("BYTES 131072-196607/*"),
        Some((131_072, 196_607, None))
    );
    assert_eq!(parse_content_range("bytes 5-5/6"), Some((5, 5, Some(6))));
    for bad in [
        "items 0-1/2",
        "bytes */100",
        "bytes 10-5/100",
        "bytes 0-100/100",
        "bytes -1-5/10",
        "bytes 0-5/abc",
        "bytes 0-5",
    ] {
        assert_eq!(parse_content_range(bad), None, "{bad}");
    }
}

#[tokio::test]
async fn async_channels_video_decodes_prefix_and_checks_headers_and_bounds() {
    let mut plain: Vec<u8> = (0..CHANNELS_PREFIX_BYTES + 512)
        .map(|i| (i % 253) as u8)
        .collect();
    plain[..8].copy_from_slice(&[0, 0, 0, 32, b'f', b't', b'y', b'p']);
    let mut encrypted = plain.clone();
    let stream = channels_prefix_keystream(42);
    apply_channels_prefix(&mut encrypted, 0, &stream);

    struct StaticHttp(crate::transport::HttpResponse);
    impl HttpTransport for StaticHttp {
        fn send<'a>(
            &'a self,
            req: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            assert_eq!(req.url.scheme(), "https");
            assert_eq!(req.url.host_str(), Some(VIDEO_HOST));
            assert!(req
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("referer") && v == REFERER));
            let resp = self.0.clone();
            Box::pin(async move { Ok(resp) })
        }
    }
    let info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a",
        "&token=t",
        42,
        Some(encrypted.len() as u64),
    );
    let ok = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "video/mp4".into()),
            ("X-ErrNo".into(), "0".into()),
            ("Content-Length".into(), encrypted.len().to_string()),
        ],
        body: encrypted.clone(),
    });
    let video = fetch_channels_video_async(&info, usize::MAX, &ok, |_, _| Ok(()))
        .await
        .unwrap();
    assert_eq!(video.bytes, plain);
    assert_eq!(video.facts.decoded_box.as_deref(), Some("ftyp"));
    assert_eq!(video.facts.content_type.as_deref(), Some("video/mp4"));

    let bad_type = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "video/mp4".into()),
            ("Content-Type".into(), "text/html".into()),
        ],
        body: encrypted.clone(),
    });
    assert_eq!(
        fetch_channels_video_async(&info, usize::MAX, &bad_type, |_, _| Ok(()))
            .await
            .unwrap_err()
            .to_string(),
        "channels_download_failed"
    );

    let folded_bad_type = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![(
            "Content-Type".into(),
            "video/mp4; codecs=\"avc1.4d401f, mp4a.40.2\", text/html".into(),
        )],
        body: encrypted.clone(),
    });
    assert_eq!(
        fetch_channels_video_async(&info, usize::MAX, &folded_bad_type, |_, _| Ok(()))
            .await
            .unwrap_err()
            .to_string(),
        "channels_download_failed"
    );

    let quoted_codecs_ok = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![
            (
                "Content-Type".into(),
                "video/mp4; codecs=\"avc1.4d401f, mp4a.40.2\"".into(),
            ),
            ("X-ErrNo".into(), "0".into()),
            ("Content-Length".into(), encrypted.len().to_string()),
        ],
        body: encrypted.clone(),
    });
    let quoted_video =
        fetch_channels_video_async(&info, usize::MAX, &quoted_codecs_ok, |_, _| Ok(()))
            .await
            .unwrap();
    assert_eq!(quoted_video.bytes, plain);
    assert_eq!(
        quoted_video.facts.content_type.as_deref(),
        Some("video/mp4")
    );

    struct TooLargeHttp;
    impl HttpTransport for TooLargeHttp {
        fn send<'a>(
            &'a self,
            _req: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            Box::pin(async { Err(crate::transport::TransportError::ResponseTooLarge.into()) })
        }
    }
    assert_eq!(
        fetch_channels_video_async(&info, usize::MAX, &TooLargeHttp, |_, _| Ok(()))
            .await
            .unwrap_err()
            .to_string(),
        "channels_media_too_large"
    );

    let short = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "video/mp4".into()),
            ("Content-Length".into(), (encrypted.len() + 10).to_string()),
        ],
        body: encrypted,
    });
    let err = fetch_channels_video_async(&info, usize::MAX, &short, |_, _| Ok(()))
        .await
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<ChannelsDownloadFailure>().unwrap().check,
        "length"
    );
}

#[tokio::test]
async fn async_channels_video_reports_progress_per_piece_and_stops_when_asked() {
    let mut plain: Vec<u8> = (0..CHANNELS_PREFIX_BYTES + 200_000)
        .map(|i| (i % 251) as u8)
        .collect();
    plain[..8].copy_from_slice(&[0, 0, 0, 32, b'f', b't', b'y', b'p']);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(7));

    /// Streams the body in 1000-byte pieces, yielding between them, and
    /// records how many pieces it delivered before it was dropped.
    struct PiecewiseHttp {
        body: Vec<u8>,
        delivered: Arc<AtomicU64>,
    }
    impl HttpTransport for PiecewiseHttp {
        fn send<'a>(
            &'a self,
            _: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            unreachable!("the downloader streams")
        }
        fn send_streaming<'a>(
            &'a self,
            _: HttpRequest,
            sink: &'a mut dyn HttpBodySink,
        ) -> crate::transport::TransportFuture<'a, Result<HttpResponseHead>> {
            Box::pin(async move {
                let head = HttpResponseHead {
                    status: 200,
                    headers: vec![
                        ("Content-Type".into(), "video/mp4".into()),
                        ("Content-Length".into(), self.body.len().to_string()),
                    ],
                };
                sink.head(&head)?;
                for piece in self.body.chunks(1000) {
                    tokio::task::yield_now().await;
                    sink.chunk(piece)?;
                    self.delivered.fetch_add(1, Ordering::AcqRel);
                }
                Ok(head)
            })
        }
    }
    let info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a",
        "&token=t",
        7,
        Some(encrypted.len() as u64),
    );
    let delivered = Arc::new(AtomicU64::new(0));
    let http = PiecewiseHttp {
        body: encrypted.clone(),
        delivered: delivered.clone(),
    };
    let mut reports = Vec::new();
    let video = fetch_channels_video_async(&info, usize::MAX, &http, |done, total| {
        reports.push((done, total));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(video.bytes, plain);
    let pieces = encrypted.len().div_ceil(1000);
    let streaming = &reports[1..reports.len() - 1];
    assert!(!streaming.is_empty(), "{reports:?}");
    assert!(streaming
        .windows(2)
        .all(|pair| pair[1].0 >= pair[0].0 + PROGRESS_STEP));
    assert_eq!(
        reports
            .iter()
            .filter(|r| r.0 == encrypted.len() as u64)
            .count(),
        1
    );
    assert_eq!(
        reports.last(),
        Some(&(encrypted.len() as u64, Some(encrypted.len() as u64)))
    );

    delivered.store(0, Ordering::Release);
    let error = fetch_channels_video_async(&info, usize::MAX, &http, |done, _| {
        anyhow::ensure!(done < PROGRESS_STEP, "media_cancelled");
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(error.to_string(), "media_cancelled");
    assert!(delivered.load(Ordering::Acquire) < pieces as u64);
}

#[tokio::test]
async fn a_different_advertised_size_is_recorded_and_an_empty_body_is_a_failure() {
    struct StaticHttp(crate::transport::HttpResponse);
    impl HttpTransport for StaticHttp {
        fn send<'a>(
            &'a self,
            _req: HttpRequest,
        ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            let resp = self.0.clone();
            Box::pin(async move { Ok(resp) })
        }
    }
    let source = "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a";
    let sized = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "video/mp4".into()),
            ("Content-Length".into(), "16".into()),
        ],
        body: vec![7; 16],
    });
    let video = fetch_channels_video_async(
        &media(source, "&token=t", 1, Some(99)),
        usize::MAX,
        &sized,
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    assert_eq!(video.facts.advertised_bytes, Some(99));
    assert_eq!(video.facts.received_bytes, 16);

    let empty = StaticHttp(crate::transport::HttpResponse {
        status: 200,
        headers: vec![("Content-Type".into(), "video/mp4".into())],
        body: vec![],
    });
    let error = fetch_channels_video_async(
        &media(source, "&token=t", 1, None),
        usize::MAX,
        &empty,
        |_, _| Ok(()),
    )
    .await
    .unwrap_err();
    let failure = error.downcast_ref::<ChannelsDownloadFailure>().unwrap();
    assert_eq!(failure.check, "empty");
    assert_eq!(error.to_string(), "channels_integrity_failed");
}

struct CountingHttp {
    response: crate::transport::HttpResponse,
    requests: AtomicU64,
}
impl HttpTransport for CountingHttp {
    fn send<'a>(
        &'a self,
        _req: HttpRequest,
    ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>> {
        self.requests.fetch_add(1, Ordering::AcqRel);
        let response = self.response.clone();
        Box::pin(async move { Ok(response) })
    }
}

#[tokio::test]
async fn async_channels_video_rejects_a_bad_status_an_error_number_and_sizes_over_the_cap() {
    const SOURCE: &str = "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a";
    let header = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let cases = [
        (
            302,
            vec![header("Location", "https://finder.video.qq.com/x")],
            vec![],
            Some(16),
            usize::MAX,
            "CDN HTTP status 302",
        ),
        (
            403,
            vec![],
            vec![],
            Some(16),
            usize::MAX,
            "CDN HTTP status 403",
        ),
        (
            200,
            vec![header("X-ErrNo", "-5103144"), header("Content-Length", "4")],
            b"abcd".to_vec(),
            None,
            usize::MAX,
            "channels_download_failed",
        ),
        (
            200,
            vec![
                header("Content-Type", "video/mp4"),
                header("Content-Length", "64"),
            ],
            vec![1; 16],
            Some(32),
            32,
            "channels_media_too_large",
        ),
    ];
    for (status, headers, body, advertised, cap, expected) in cases {
        let http = CountingHttp {
            response: crate::transport::HttpResponse {
                status,
                headers,
                body,
            },
            requests: AtomicU64::new(0),
        };
        let info = media(SOURCE, "&token=t", 1, advertised);
        let error = fetch_channels_video_async(&info, cap, &http, |_, _| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), expected, "status {status}");
        assert_eq!(http.requests.load(Ordering::Acquire), 1, "status {status}");
    }

    let http = CountingHttp {
        response: crate::transport::HttpResponse {
            status: 200,
            headers: vec![header("Content-Type", "video/mp4")],
            body: vec![7; 16],
        },
        requests: AtomicU64::new(0),
    };
    let mut by_cdn_size = media(SOURCE, "&token=t", 1, None);
    by_cdn_size.cdn_file_size = Some(100);
    for info in [media(SOURCE, "&token=t", 1, Some(100)), by_cdn_size] {
        let error = fetch_channels_video_async(&info, 99, &http, |_, _| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "channels_media_too_large");
    }
    assert_eq!(http.requests.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn stream_range_at_zero_and_across_prefix_boundary_decodes_in_chunks() {
    let plain = sample_mp4(CHANNELS_PREFIX_BYTES + 24_000);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(99));

    struct RangeHttp {
        body: Vec<u8>,
        piece_size: usize,
    }
    impl HttpTransport for RangeHttp {
        fn send<'a>(
            &'a self,
            _: HttpRequest,
        ) -> TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            unreachable!("uses send_streaming_async")
        }

        fn send_streaming_async<'a>(
            &'a self,
            req: HttpRequest,
            sink: &'a mut dyn AsyncHttpBodySink,
        ) -> TransportFuture<'a, Result<HttpResponseHead>> {
            Box::pin(async move {
                assert_eq!(req.url.scheme(), "https");
                assert_eq!(req.url.host_str(), Some(VIDEO_HOST));
                assert_eq!(req.max_response_bytes, usize::MAX);
                assert!(req
                    .headers
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("accept-encoding") && v == "identity"));
                let range_header = req
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                    .map(|(_, v)| v.as_str());
                let (status, start, end) = match range_header {
                    Some(v) => {
                        let spec = v.strip_prefix("bytes=").unwrap();
                        let (s, e) = spec.split_once('-').unwrap();
                        let start: usize = s.parse().unwrap();
                        let end = if e.is_empty() {
                            self.body.len() - 1
                        } else {
                            e.parse::<usize>().unwrap().min(self.body.len() - 1)
                        };
                        (206, start, end)
                    }
                    None => (200, 0, self.body.len() - 1),
                };
                let slice = &self.body[start..=end];
                let mut headers = vec![
                    ("Content-Type".into(), "application/octet-stream".into()),
                    ("X-ErrNo".into(), "0".into()),
                    ("Content-Length".into(), slice.len().to_string()),
                ];
                if status == 206 {
                    headers.push((
                        "Content-Range".into(),
                        format!("bytes {start}-{end}/{}", self.body.len()),
                    ));
                }
                let head = HttpResponseHead { status, headers };
                sink.head(&head).await?;
                for piece in slice.chunks(self.piece_size) {
                    sink.chunk(piece).await?;
                }
                Ok(head)
            })
        }
    }

    let info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a",
        "&token=t",
        99,
        Some(encrypted.len() as u64),
    );
    let http = RangeHttp {
        body: encrypted,
        piece_size: 3_333,
    };

    // 1. Offset 0 across chunk boundaries (also upgrades application/octet-stream -> video/mp4).
    let mut at_zero = CollectRangeSink::default();
    let facts =
        stream_channels_video_range_async(&info, Some((0, Some(70_000))), &http, &mut at_zero)
            .await
            .unwrap();
    assert_eq!(at_zero.bytes, plain[..=70_000]);
    assert_eq!(facts.decoded_box.as_deref(), Some("ftyp"));
    let head = at_zero.head.unwrap();
    assert_eq!(head.status, 206);
    assert_eq!(head.start, 0);
    assert_eq!(head.end, Some(70_000));
    assert_eq!(head.total_bytes, Some(plain.len() as u64));
    assert_eq!(head.content_type, "video/mp4");

    // 2. Range spanning the 128 KiB XOR boundary.
    let span_start = (CHANNELS_PREFIX_BYTES - 4_096) as u64;
    let span_end = (CHANNELS_PREFIX_BYTES + 8_191) as u64;
    let mut span = CollectRangeSink::default();
    stream_channels_video_range_async(&info, Some((span_start, Some(span_end))), &http, &mut span)
        .await
        .unwrap();
    assert_eq!(span.bytes, plain[span_start as usize..=span_end as usize]);
    assert_eq!(span.head.unwrap().start, span_start);
}

#[tokio::test]
async fn stream_range_past_prefix_allows_videos_above_512_mib_without_xor() {
    const HUGE_TOTAL: u64 = 750 * 1024 * 1024;
    let start = 600 * 1024 * 1024u64;
    let payload: Vec<u8> = (0..16_384).map(|i| ((i * 13) % 251) as u8).collect();
    let end = start + payload.len() as u64 - 1;

    struct HugeRangeHttp {
        start: u64,
        end: u64,
        total: u64,
        payload: Vec<u8>,
    }
    impl HttpTransport for HugeRangeHttp {
        fn send<'a>(
            &'a self,
            req: HttpRequest,
        ) -> TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            assert_eq!(req.max_response_bytes, MAX_CHANNELS_VIDEO_BYTES);
            assert!(req.headers.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("range")
                    && v == &format!("bytes={}-{}", self.start, self.end)
            }));
            let resp = crate::transport::HttpResponse {
                status: 206,
                headers: vec![
                    ("Content-Type".into(), "video/mp4".into()),
                    ("X-ErrNo".into(), "0".into()),
                    ("Content-Length".into(), self.payload.len().to_string()),
                    (
                        "Content-Range".into(),
                        format!("bytes {}-{}/{}", self.start, self.end, self.total),
                    ),
                ],
                body: self.payload.clone(),
            };
            Box::pin(async move { Ok(resp) })
        }
    }

    let mut info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=huge",
        "&token=t",
        12345,
        Some(HUGE_TOTAL),
    );
    info.cdn_file_size = Some(HUGE_TOTAL);
    let http = HugeRangeHttp {
        start,
        end,
        total: HUGE_TOTAL,
        payload: payload.clone(),
    };
    let mut sink = CollectRangeSink::default();
    let facts =
        stream_channels_video_range_async(&info, Some((start, Some(end))), &http, &mut sink)
            .await
            .unwrap();
    // Bytes after 128 KiB are untouched raw MP4 data.
    assert_eq!(sink.bytes, payload);
    assert_eq!(facts.advertised_bytes, Some(HUGE_TOTAL));
    assert_eq!(facts.received_bytes, payload.len() as u64);
    let head = sink.head.unwrap();
    assert_eq!(head.status, 206);
    assert_eq!(head.start, start);
    assert_eq!(head.end, Some(end));
    assert_eq!(head.total_bytes, Some(HUGE_TOTAL));
}

#[tokio::test]
async fn stream_range_maps_404_410_to_unavailable_rejects_bad_container_and_handles_200_fallback() {
    const SOURCE: &str = "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=a";
    let mut info = media(SOURCE, "&token=t", 5, Some(700 * 1024 * 1024));
    info.cdn_file_size = Some(700 * 1024 * 1024);

    for status in [404u16, 410] {
        let http = CountingHttp {
            response: crate::transport::HttpResponse {
                status,
                headers: vec![],
                body: vec![],
            },
            requests: AtomicU64::new(0),
        };
        let mut sink = CollectRangeSink::default();
        let err =
            stream_channels_video_range_async(&info, Some((0, Some(65535))), &http, &mut sink)
                .await
                .unwrap_err();
        assert_eq!(err.to_string(), "channels_post_unavailable");
        assert_eq!(CdnHttpStatus::find(&err).map(|s| s.status), Some(status));
        assert!(sink.head.is_none());
    }

    // Corrupt / wrong-key container at offset 0 fails with channels_integrity_failed before head.
    let bad_http = CountingHttp {
        response: crate::transport::HttpResponse {
            status: 206,
            headers: vec![
                ("Content-Type".into(), "video/mp4".into()),
                ("Content-Length".into(), "64".into()),
                ("Content-Range".into(), "bytes 0-63/1000000".into()),
            ],
            body: vec![0xAA; 64],
        },
        requests: AtomicU64::new(0),
    };
    let mut bad_sink = CollectRangeSink::default();
    let err =
        stream_channels_video_range_async(&info, Some((0, Some(63))), &bad_http, &mut bad_sink)
            .await
            .unwrap_err();
    assert_eq!(err.to_string(), "channels_integrity_failed");
    assert_eq!(
        err.downcast_ref::<ChannelsDownloadFailure>().unwrap().check,
        "container"
    );
    assert!(bad_sink.head.is_none());

    // Upstream ignoring Range and replying 200 OK still decodes cleanly from offset 0.
    let small_mp4 = sample_mp4(128);
    let mut encrypted_small = small_mp4.clone();
    apply_channels_prefix(&mut encrypted_small, 0, &channels_prefix_keystream(5));
    let fallback_http = CountingHttp {
        response: crate::transport::HttpResponse {
            status: 200,
            headers: vec![
                ("Content-Type".into(), "video/mp4".into()),
                ("Content-Length".into(), encrypted_small.len().to_string()),
            ],
            body: encrypted_small,
        },
        requests: AtomicU64::new(0),
    };
    let mut ok_sink = CollectRangeSink::default();
    stream_channels_video_range_async(&info, Some((64, Some(127))), &fallback_http, &mut ok_sink)
        .await
        .unwrap();
    assert_eq!(ok_sink.bytes, small_mp4);
    assert_eq!(ok_sink.head.unwrap().status, 200);
}

#[test]
fn validate_leading_video_container_handles_u64_max_largesize_without_overflow() {
    // Valid 24-byte ftyp box followed by a 64-bit largesize box whose size would wrap u64.
    let mut prefix = Vec::new();
    prefix.extend_from_slice(&24u32.to_be_bytes());
    prefix.extend_from_slice(b"ftyp");
    prefix.extend_from_slice(b"isom");
    prefix.extend_from_slice(&0u32.to_be_bytes());
    prefix.extend_from_slice(b"isommp41");
    prefix.extend_from_slice(&1u32.to_be_bytes());
    prefix.extend_from_slice(b"mdat");
    prefix.extend_from_slice(&(u64::MAX - 4).to_be_bytes());
    let media_type = validate_leading_video_container(&prefix, None, false).unwrap();
    assert_eq!(media_type, "video/mp4");
    assert!(validate_leading_video_container(&prefix, Some(1024), false).is_err());
}

#[tokio::test]
async fn stream_range_nonzero_inside_prefix_fetches_from_zero_and_trims() {
    let plain = sample_mp4(CHANNELS_PREFIX_BYTES + 24_000);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(99));

    struct CorruptNonZeroPrefixHttp {
        body: Vec<u8>,
        seen_ranges: std::sync::Mutex<Vec<String>>,
    }
    impl HttpTransport for CorruptNonZeroPrefixHttp {
        fn send<'a>(
            &'a self,
            _: HttpRequest,
        ) -> TransportFuture<'a, Result<crate::transport::HttpResponse>> {
            unreachable!("uses send_streaming_async")
        }

        fn send_streaming_async<'a>(
            &'a self,
            req: HttpRequest,
            sink: &'a mut dyn AsyncHttpBodySink,
        ) -> TransportFuture<'a, Result<HttpResponseHead>> {
            Box::pin(async move {
                let raw = req
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("range"))
                    .map(|(_, v)| v.clone())
                    .expect("range header");
                self.seen_ranges.lock().unwrap().push(raw.clone());
                let (s, e) = raw.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
                let start: usize = s.parse().unwrap();
                let end = if e.is_empty() {
                    self.body.len() - 1
                } else {
                    e.parse::<usize>().unwrap().min(self.body.len() - 1)
                };
                let mut slice = self.body[start..=end].to_vec();
                // Reproduce the Channels CDN quirk: non-zero range starts inside
                // the encrypted 128 KiB prefix yield corrupted bytes for < 128 KiB.
                if start > 0 && start < CHANNELS_PREFIX_BYTES {
                    let corrupt_end = CHANNELS_PREFIX_BYTES.saturating_sub(start).min(slice.len());
                    for byte in &mut slice[..corrupt_end] {
                        *byte ^= 0xFF;
                    }
                }
                let head = HttpResponseHead {
                    status: 206,
                    headers: vec![
                        ("Content-Type".into(), "application/octet-stream".into()),
                        ("X-ErrNo".into(), "0".into()),
                        ("Content-Length".into(), slice.len().to_string()),
                        (
                            "Content-Range".into(),
                            format!("bytes {start}-{end}/{}", self.body.len()),
                        ),
                    ],
                };
                sink.head(&head).await?;
                for piece in slice.chunks(4_096) {
                    sink.chunk(piece).await?;
                }
                Ok(head)
            })
        }
    }

    let info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=prefix",
        "&token=t",
        99,
        Some(encrypted.len() as u64),
    );
    let http = CorruptNonZeroPrefixHttp {
        body: encrypted,
        seen_ranges: std::sync::Mutex::new(Vec::new()),
    };

    for (start, end, expected_upstream) in [
        (8u64, 27u64, "bytes=0-27"),
        (32u64, 39u64, "bytes=0-39"),
        (
            (CHANNELS_PREFIX_BYTES - 4_096) as u64,
            (CHANNELS_PREFIX_BYTES + 8_191) as u64,
            "bytes=0-139263",
        ),
        (
            CHANNELS_PREFIX_BYTES as u64,
            (CHANNELS_PREFIX_BYTES + 4_095) as u64,
            "bytes=131072-135167",
        ),
    ] {
        let mut sink = CollectRangeSink::default();
        stream_channels_video_range_async(&info, Some((start, Some(end))), &http, &mut sink)
            .await
            .unwrap();
        assert_eq!(sink.bytes, plain[start as usize..=end as usize]);
        let head = sink.head.unwrap();
        assert_eq!(head.status, 206);
        assert_eq!(head.start, start);
        assert_eq!(head.end, Some(end));
        assert_eq!(head.content_length, Some(end - start + 1));
        assert_eq!(head.total_bytes, Some(plain.len() as u64));
        if start < CHANNELS_PREFIX_BYTES as u64 {
            assert_eq!(head.content_type, "video/mp4");
        }
        assert_eq!(
            http.seen_ranges.lock().unwrap().last().map(String::as_str),
            Some(expected_upstream)
        );
    }
}

#[tokio::test]
async fn stream_range_nonzero_prefix_past_eof_returns_unsatisfiable() {
    let plain = sample_mp4(128);
    let mut encrypted = plain.clone();
    apply_channels_prefix(&mut encrypted, 0, &channels_prefix_keystream(7));
    let info = media(
        "http://wxapp.tc.qq.com/251/20302/stodownload?encfilekey=small",
        "&token=t",
        7,
        Some(encrypted.len() as u64),
    );
    let http = CountingHttp {
        response: crate::transport::HttpResponse {
            status: 206,
            headers: vec![
                ("Content-Type".into(), "video/mp4".into()),
                ("Content-Length".into(), encrypted.len().to_string()),
                (
                    "Content-Range".into(),
                    format!("bytes 0-{}/{}", encrypted.len() - 1, encrypted.len()),
                ),
            ],
            body: encrypted,
        },
        requests: AtomicU64::new(0),
    };
    let mut sink = CollectRangeSink::default();
    let err = stream_channels_video_range_async(&info, Some((256, Some(300))), &http, &mut sink)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "channels_range_not_satisfiable");
    assert!(sink.head.is_none());

    // Upstream clamping 206 short of `start` when total > start is a download failure, not 416.
    let truncated_http = CountingHttp {
        response: crate::transport::HttpResponse {
            status: 206,
            headers: vec![
                ("Content-Type".into(), "video/mp4".into()),
                ("Content-Length".into(), "128".into()),
                ("Content-Range".into(), "bytes 0-127/1000000".into()),
            ],
            body: plain.clone(),
        },
        requests: AtomicU64::new(0),
    };
    let mut trunc_sink = CollectRangeSink::default();
    let err = stream_channels_video_range_async(
        &info,
        Some((256, Some(300))),
        &truncated_http,
        &mut trunc_sink,
    )
    .await
    .unwrap_err();
    assert_eq!(err.to_string(), "channels_download_failed");
    assert!(trunc_sink.head.is_none());
}
