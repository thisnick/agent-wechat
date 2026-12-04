//! Download and decode one WeChat Channels video from freshly resolved playback material.
//!
//! The address and token come from the authenticated detail reply and are used once. The request
//! goes only to the Channels video host, pinned to a checked public address, without redirects or
//! proxies. The first 128 KiB are decoded while bytes arrive; the rest is stored as received.
use crate::transport::{HttpBodySink, HttpMethod, HttpRequest, HttpResponseHead, HttpTransport};
use anyhow::{ensure, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use wechat_media::channels::{apply_channels_prefix, channels_prefix_keystream};

/// Upper bound on a Channels video download.
pub const MAX_CHANNELS_VIDEO_BYTES: usize = super::MAX_VIDEO_DOWNLOAD_BYTES;
const VIDEO_HOST: &str = "finder.video.qq.com";
/// Host the detail reply uses for the same objects; the player rewrites it to [`VIDEO_HOST`].
const LEGACY_HOST: &str = "wxapp.tc.qq.com";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 MicroMessenger";
const REFERER: &str = "https://channels.weixin.qq.com/";

/// What the CDN delivered, kept for checks and failure diagnostics. Holds no address, token or
/// key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelsDownloadFacts {
    /// Video size the detail reply advertised, when present.
    pub advertised_bytes: Option<u64>,
    /// CDN copy size the detail reply advertised, when present.
    pub advertised_cdn_bytes: Option<u64>,
    /// `Content-Length` of the response, when present.
    pub content_length: Option<u64>,
    /// Bytes actually received.
    pub received_bytes: u64,
    /// Media type of the response, when it is a plain `type/subtype`.
    pub content_type: Option<String>,
    /// Box type at offset 4 as received, when printable.
    pub encoded_box: Option<String>,
    /// Box type at offset 4 after decoding the prefix, when printable.
    pub decoded_box: Option<String>,
}

/// A downloaded Channels video: the decoded bytes and what the CDN delivered.
pub struct ChannelsVideo {
    /// Decoded MP4 bytes.
    pub bytes: Vec<u8>,
    /// Sizes, media type and box types observed during the download.
    pub facts: ChannelsDownloadFacts,
}

impl std::fmt::Debug for ChannelsVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelsVideo")
            .field("bytes", &self.bytes.len())
            .field("facts", &self.facts)
            .finish()
    }
}

/// A downloaded video failed a check. Its message is the stable code
/// `channels_integrity_failed`; `check` names which check and `facts` say what arrived.
#[derive(Debug, Clone)]
pub struct ChannelsDownloadFailure {
    /// `empty`, `length` (fewer or more bytes than `Content-Length`) or `container`.
    pub check: &'static str,
    /// What the CDN delivered.
    pub facts: ChannelsDownloadFacts,
}

impl std::fmt::Display for ChannelsDownloadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("channels_integrity_failed")
    }
}

impl std::error::Error for ChannelsDownloadFailure {}

/// The four-byte box type at offset 4, when it is printable ASCII.
pub fn channels_box_type(bytes: &[u8]) -> Option<String> {
    let kind = bytes.get(4..8)?;
    kind.iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b' ')
        .then(|| String::from_utf8_lossy(kind).into_owned())
}

/// Build the download address the way the official player does: the returned address with its
/// token appended, over HTTPS, on the video host.
pub fn channels_video_url(media: &crate::ChannelsMedia) -> Result<url::Url> {
    let (url, token) = media.transport();
    let mut address = url::Url::parse(&format!("{url}{token}"))
        .map_err(|_| anyhow::anyhow!("channels_unsupported_media"))?;
    ensure!(
        matches!(address.scheme(), "http" | "https")
            && address.username().is_empty()
            && address.password().is_none()
            && address.port().is_none()
            && address.fragment().is_none(),
        "channels_unsupported_media"
    );
    match address.host_str() {
        Some(LEGACY_HOST) => address
            .set_host(Some(VIDEO_HOST))
            .map_err(|_| anyhow::anyhow!("channels_unsupported_media"))?,
        Some(VIDEO_HOST) => {}
        _ => anyhow::bail!("channels_unsupported_media"),
    }
    address
        .set_scheme("https")
        .map_err(|_| anyhow::anyhow!("channels_unsupported_media"))?;
    Ok(address)
}

fn split_http_list_unquoted(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in value.char_indices() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            parts.push(&value[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

/// Asynchronously download one Channels post's video and return the decoded MP4
/// bytes using a pluggable [`HttpTransport`].
///
/// `max_bytes` caps the transfer below [`MAX_CHANNELS_VIDEO_BYTES`]. The
/// caller's [`HttpTransport`] must not follow HTTP redirects and is responsible
/// for network/SSRF boundaries.
/// On native targets, `transport::NativeHttpTransport` built with
/// `DestinationPolicy::PublicOnly` provides that boundary.
pub async fn fetch_channels_video_async(
    media: &crate::ChannelsMedia,
    max_bytes: usize,
    http: &dyn HttpTransport,
    mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
) -> Result<ChannelsVideo> {
    let url = channels_video_url(media)?;
    let cap = max_bytes.min(MAX_CHANNELS_VIDEO_BYTES) as u64;
    let advertised = [media.file_size, media.cdn_file_size];
    ensure!(
        advertised.iter().flatten().all(|size| *size <= cap),
        "channels_media_too_large"
    );
    progress(0, None)?;
    let counters = ChannelsCounters::default();
    let mut sink = ChannelsSink {
        cap,
        stream: channels_prefix_keystream(media.decode_key()),
        bytes: Vec::new(),
        encoded_head: Vec::with_capacity(8),
        content_type: None,
        total: None,
        failed: false,
        counters: &counters,
    };
    let request = HttpRequest {
        method: HttpMethod::Get,
        url,
        headers: vec![
            ("Accept-Encoding".into(), "identity".into()),
            ("User-Agent".into(), USER_AGENT.into()),
            ("Referer".into(), REFERER.into()),
        ],
        body: Vec::new(),
        timeout: timeout_for(media.file_size.or(media.cdn_file_size)),
        max_response_bytes: cap as usize,
    };
    // Report progress from this task as pieces arrive, every 64 KiB; the
    // final count is reported once below. An
    // error from `progress` (a cancelled job) drops the transfer and stops it.
    let result = {
        let mut transfer = http.send_streaming(request, &mut sink);
        let mut reported = 0u64;
        std::future::poll_fn(|context| {
            let poll = transfer.as_mut().poll(context);
            if poll.is_pending() {
                let received = counters.received.load(Ordering::Acquire);
                if received >= reported + PROGRESS_STEP {
                    reported = received;
                    if let Err(error) = progress(received, counters.total()) {
                        return std::task::Poll::Ready(Err(Stop::Caller(error)));
                    }
                }
            }
            poll.map(|result| result.map(|_| ()).map_err(Stop::Transfer))
        })
        .await
    };
    match result {
        Ok(()) => {}
        Err(Stop::Caller(error)) => return Err(error),
        // The sink's own checks keep their error codes.
        Err(Stop::Transfer(error)) if sink.failed => return Err(error),
        Err(Stop::Transfer(error)) => {
            return Err(super::download_failure(
                &error,
                "channels_media_too_large",
                "channels_download_failed",
                "channels_download_failed",
            ))
        }
    }
    let ChannelsSink {
        bytes,
        encoded_head,
        content_type,
        total,
        ..
    } = sink;
    progress(bytes.len() as u64, total)?;
    let facts = ChannelsDownloadFacts {
        advertised_bytes: media.file_size,
        advertised_cdn_bytes: media.cdn_file_size,
        content_length: total,
        received_bytes: bytes.len() as u64,
        content_type,
        encoded_box: channels_box_type(&encoded_head),
        decoded_box: channels_box_type(&bytes),
    };
    let check = if bytes.is_empty() {
        Some("empty")
    } else if total.is_some_and(|n| n != facts.received_bytes) {
        Some("length")
    } else {
        None
    };
    if let Some(check) = check {
        return Err(ChannelsDownloadFailure { check, facts }.into());
    }
    Ok(ChannelsVideo { bytes, facts })
}

/// Bytes between progress reports for a streamed Channels download.
const PROGRESS_STEP: u64 = 64 * 1024;

/// Byte counts shared between a streamed Channels download and the task that
/// reports its progress.
#[derive(Default)]
struct ChannelsCounters {
    received: AtomicU64,
    total: AtomicU64,
    total_known: AtomicBool,
}

impl ChannelsCounters {
    fn total(&self) -> Option<u64> {
        self.total_known
            .load(Ordering::Acquire)
            .then(|| self.total.load(Ordering::Acquire))
    }
}

/// Why a streamed download stopped early.
enum Stop {
    /// The caller's progress callback returned an error.
    Caller(anyhow::Error),
    /// The transfer failed, or the sink rejected the response.
    Transfer(anyhow::Error),
}

/// Checks the response head and decodes the body as it streams in.
struct ChannelsSink<'c> {
    cap: u64,
    stream: wechat_media::channels::ChannelsPrefixStream,
    bytes: Vec<u8>,
    encoded_head: Vec<u8>,
    content_type: Option<String>,
    total: Option<u64>,
    /// The sink rejected the response; its error is returned unchanged.
    failed: bool,
    counters: &'c ChannelsCounters,
}

impl ChannelsSink<'_> {
    fn check_head(&mut self, head: &HttpResponseHead) -> Result<()> {
        if head.status != 200 {
            anyhow::bail!("CDN HTTP status {}", head.status);
        }
        ensure!(
            head.header_values("x-errno")
                .into_iter()
                .all(|errno| errno.trim() == "0"),
            "channels_download_failed"
        );
        ensure!(
            head.header_values("content-encoding")
                .into_iter()
                .all(|v| v.trim().eq_ignore_ascii_case("identity")),
            "channels_download_failed"
        );
        let raw_content_types = head.header_values("content-type");
        let content_type_parts: Vec<&str> = raw_content_types
            .iter()
            .flat_map(|value| split_http_list_unquoted(value))
            .collect();
        ensure!(
            content_type_parts.iter().all(|kind| {
                let trimmed = kind.trim().to_ascii_lowercase();
                trimmed.starts_with("video/") || trimmed.starts_with("application/octet-stream")
            }),
            "channels_download_failed"
        );
        self.content_type = content_type_parts
            .first()
            .map(|kind| {
                kind.to_ascii_lowercase()
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .filter(|kind| {
                kind.len() <= 64
                    && kind.contains('/')
                    && kind
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/.+-".contains(&b))
            });
        self.total = head
            .content_length()
            .map_err(|_| anyhow::anyhow!("channels_download_failed"))?;
        if let Some(length) = self.total {
            ensure!(length <= self.cap, "channels_media_too_large");
            self.counters.total.store(length, Ordering::Release);
            self.counters.total_known.store(true, Ordering::Release);
            self.bytes
                .reserve(usize::try_from(length).unwrap_or(0).min(16 * 1024 * 1024));
        }
        Ok(())
    }

    fn accept(&mut self, piece: &[u8]) -> Result<()> {
        ensure!(
            (self.bytes.len() + piece.len()) as u64 <= self.cap,
            "channels_media_too_large"
        );
        if self.encoded_head.len() < 8 {
            let wanted = (8 - self.encoded_head.len()).min(piece.len());
            self.encoded_head.extend_from_slice(&piece[..wanted]);
        }
        let offset = self.bytes.len() as u64;
        let start = self.bytes.len();
        self.bytes.extend_from_slice(piece);
        apply_channels_prefix(&mut self.bytes[start..], offset, &self.stream);
        self.counters
            .received
            .store(self.bytes.len() as u64, Ordering::Release);
        Ok(())
    }
}

impl HttpBodySink for ChannelsSink<'_> {
    fn head(&mut self, head: &HttpResponseHead) -> Result<()> {
        self.check_head(head).inspect_err(|_| self.failed = true)
    }

    fn chunk(&mut self, bytes: &[u8]) -> Result<()> {
        self.accept(bytes).inspect_err(|_| self.failed = true)
    }
}

fn timeout_for(expected: Option<u64>) -> Duration {
    // At least two minutes, plus one second per MiB, at most thirty minutes.
    let seconds = expected.map_or(0, |bytes| bytes / (1024 * 1024));
    Duration::from_secs((120 + seconds).min(30 * 60))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_media::channels::CHANNELS_PREFIX_BYTES;

    fn media(url: &str, token: &str, key: u64, size: Option<u64>) -> crate::ChannelsMedia {
        crate::ChannelsMedia::for_tests(url, token, key, size)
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
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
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
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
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
        use std::sync::Arc;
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
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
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
        // A start report, one per 64 KiB received while streaming, and the
        // final total once.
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

        // A progress error stops the transfer and is returned unchanged.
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
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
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

    /// Answers every request with one response and counts the requests.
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
        // Each response is otherwise acceptable, so only the named field can refuse it:
        // (status, headers, body, advertised size, byte cap, expected error).
        let cases = [
            // A redirect is not followed.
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
            // The declared length is over the cap although the bytes sent are not.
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

        // An advertised size over the cap is refused before any request, whichever field has it.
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
}
