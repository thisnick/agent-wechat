//! Download and decode one WeChat Channels video from freshly resolved playback material.
//!
//! The address and token come from the authenticated detail reply and are used once. The request
//! goes only to the Channels video host, pinned to a checked public address, without redirects or
//! proxies. The first 128 KiB are decoded while bytes arrive; the rest is stored as received.
use crate::errors::CdnHttpStatus;
use crate::transport::{
    AsyncHttpBodySink, HttpBodySink, HttpMethod, HttpRequest, HttpResponseHead, HttpTransport,
    MaybeSend, TransportFuture,
};
use anyhow::{ensure, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use wechat_media::channels::{
    apply_channels_prefix, channels_prefix_keystream, ChannelsPrefixStream, CHANNELS_PREFIX_BYTES,
};

/// Upper bound on a Channels video download.
pub const MAX_CHANNELS_VIDEO_BYTES: usize = super::MAX_VIDEO_DOWNLOAD_BYTES;
const VIDEO_HOST: &str = "finder.video.qq.com";
/// Host the detail reply uses for the same objects; the player rewrites it to [`VIDEO_HOST`].
const LEGACY_HOST: &str = "wxapp.tc.qq.com";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Safari/537.36 MicroMessenger";
const REFERER: &str = "https://channels.weixin.qq.com/";
/// Leading bytes buffered at offset 0 before validating a streamed MP4 header.
const CONTAINER_PROBE_BYTES: usize = 64 * 1024;
/// Maximum decoded chunk emitted per [`ChannelsRangeSink::chunk`] call.
const STREAM_CHUNK_BYTES: usize = 256 * 1024;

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

/// Metadata parsed from a streaming Channels video response before decoded body
/// bytes are delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelsRangeHead {
    /// HTTP status returned by the Channels CDN (`200` or `206`).
    pub status: u16,
    /// First absolute byte offset delivered by this stream.
    pub start: u64,
    /// Inclusive last absolute byte offset delivered by this stream, when known.
    pub end: Option<u64>,
    /// Total length of the complete video object, when reported by the CDN.
    pub total_bytes: Option<u64>,
    /// Declared byte length of this response body, when reported by the CDN.
    pub content_length: Option<u64>,
    /// Canonical media type of the response (for example `video/mp4`).
    pub content_type: String,
}

/// Streaming consumer for [`stream_channels_video_range_async`].
pub trait ChannelsRangeSink: MaybeSend {
    /// Receive verified response metadata before any decoded body chunks arrive.
    fn head<'a>(&'a mut self, head: ChannelsRangeHead) -> TransportFuture<'a, Result<()>>;

    /// Receive the next decoded chunk of video bytes in stream order.
    fn chunk<'a>(&'a mut self, bytes: Vec<u8>) -> TransportFuture<'a, Result<()>>;
}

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

fn validate_channels_headers(head: &HttpResponseHead) -> Result<(Option<String>, Option<u64>)> {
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
    let content_type = content_type_parts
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
    let content_length = head
        .content_length()
        .map_err(|_| anyhow::anyhow!("channels_download_failed"))?;
    Ok((content_type, content_length))
}

fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let trimmed = value.trim();
    let (unit, rest) = trimmed.split_once(char::is_whitespace)?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (bounds, total) = rest.trim().split_once('/')?;
    let (start, end) = bounds.split_once('-')?;
    if !start.bytes().all(|b| b.is_ascii_digit()) || !end.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let start: u64 = start.parse().ok()?;
    let end: u64 = end.parse().ok()?;
    if end < start {
        return None;
    }
    let total = if total == "*" {
        None
    } else {
        if !total.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u64 = total.parse().ok()?;
        if end >= n {
            return None;
        }
        Some(n)
    };
    Some((start, end, total))
}

fn channels_request_headers(range: Option<(u64, Option<u64>)>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Accept-Encoding".into(), "identity".into()),
        ("User-Agent".into(), USER_AGENT.into()),
        ("Referer".into(), REFERER.into()),
    ];
    if let Some((start, end)) = range {
        let value = match end {
            Some(end) => format!("bytes={start}-{end}"),
            None => format!("bytes={start}-"),
        };
        headers.push(("Range".into(), value));
    }
    headers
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
        headers: channels_request_headers(None),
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

/// Stream one Channels video (or a byte range of it) into `sink`.
///
/// Only transports that override [`HttpTransport::send_streaming_async`] (such
/// as `NativeHttpTransport`) stream without buffering the full object and can
/// exceed [`MAX_CHANNELS_VIDEO_BYTES`]; transports that fall back to the
/// trait's buffered [`HttpTransport::send`] implementation cap each response at
/// [`MAX_CHANNELS_VIDEO_BYTES`]. Only bytes `0..131_072` are XOR-decoded in
/// flight, and later bytes pass through unchanged in bounded chunks.
///
/// When `range` is `Some((start, end))`, an HTTP `Range` header is sent
/// (`bytes={start}-{end}` or `bytes={start}-`). Because the Channels CDN only
/// serves valid XOR-encoded bytes for the 128 KiB prefix when a range starts at
/// byte `0`, ranges with `0 < start < 131_072` are requested from byte `0`
/// upstream and the leading `start` decoded bytes are discarded before reaching
/// `sink` when upstream responds `206 Partial Content`. Both `206 Partial
/// Content` and `200 OK` (when upstream ignores `Range`) are supported; HTTP
/// 404/410 map to `channels_post_unavailable`. When streaming from offset `0`,
/// the decoded leading container header is validated before
/// [`ChannelsRangeSink::head`] is invoked.
pub async fn stream_channels_video_range_async(
    media: &crate::ChannelsMedia,
    range: Option<(u64, Option<u64>)>,
    http: &dyn HttpTransport,
    sink: &mut (impl ChannelsRangeSink + ?Sized),
) -> Result<ChannelsDownloadFacts> {
    if let Some((start, Some(end))) = range {
        ensure!(end >= start, "channels_range_not_satisfiable");
    }
    let url = channels_video_url(media)?;
    let (upstream_range, prefix_skip) = match range {
        Some((start, end)) if start > 0 && start < CHANNELS_PREFIX_BYTES as u64 => {
            (Some((0, end)), start)
        }
        other => (other, 0),
    };
    let expected_window = match upstream_range {
        Some((start, Some(end))) => Some(end.saturating_sub(start).saturating_add(1)),
        _ => media.file_size.or(media.cdn_file_size),
    };
    let request = HttpRequest {
        method: HttpMethod::Get,
        url,
        headers: channels_request_headers(upstream_range),
        body: Vec::new(),
        timeout: timeout_for(expected_window),
        max_response_bytes: usize::MAX,
    };
    let mut adapter = ChannelsRangeAdapter {
        media,
        requested: upstream_range,
        prefix_skip,
        remaining_skip: 0,
        sink,
        stream: None,
        pending_head: None,
        head_sent: false,
        start_offset: 0,
        expected_bytes: None,
        total_bytes: None,
        received_bytes: 0,
        status: 0,
        raw_content_type: None,
        encoded_head: Vec::with_capacity(8),
        decoded_head: Vec::with_capacity(8),
        leading_buf: Vec::new(),
        preserve_error: false,
    };
    match http.send_streaming_async(request, &mut adapter).await {
        Ok(_) => adapter.finish().await,
        Err(error) if adapter.preserve_error => Err(error),
        Err(error) => Err(super::download_failure(
            &error,
            "channels_download_failed",
            "channels_download_failed",
            "channels_download_failed",
        )),
    }
}

/// Validate a leading decoded prefix when streaming from byte 0 of a large or
/// partial MP4/QuickTime object. Uses [`wechat_media::inspect_video_container`]
/// for complete `ftyp` boxes and validates top-level box framing within `prefix`.
fn validate_leading_video_container(
    prefix: &[u8],
    total_bytes: Option<u64>,
    allow_short_probe: bool,
) -> Result<&'static str> {
    if prefix.len() < 8 {
        ensure!(
            allow_short_probe && total_bytes.is_none_or(|t| t >= 8),
            "invalid_video_source"
        );
        return Ok("video/mp4");
    }
    let mut offset = 0usize;
    let mut boxes = 0usize;
    let mut file_type = false;
    let mut content_type: Option<&'static str> = None;
    while offset + 8 <= prefix.len() {
        boxes += 1;
        ensure!(boxes <= 65_536, "invalid_video_source");
        let size32 = u32::from_be_bytes(prefix[offset..offset + 4].try_into().unwrap());
        let kind: [u8; 4] = prefix[offset + 4..offset + 8].try_into().unwrap();
        if boxes == 1 {
            ensure!(
                matches!(
                    &kind,
                    b"ftyp"
                        | b"moov"
                        | b"mdat"
                        | b"free"
                        | b"skip"
                        | b"wide"
                        | b"pnot"
                        | b"uuid"
                        | b"meta"
                ),
                "invalid_video_source"
            );
        }
        let (size, header) = match size32 {
            0 => (
                total_bytes
                    .map(|total| total.saturating_sub(offset as u64))
                    .unwrap_or(u64::MAX),
                8u64,
            ),
            1 => {
                if offset + 16 > prefix.len() {
                    break;
                }
                (
                    u64::from_be_bytes(prefix[offset + 8..offset + 16].try_into().unwrap()),
                    16u64,
                )
            }
            n => (u64::from(n), 8u64),
        };
        ensure!(size >= header, "invalid_video_source");
        if let Some(total) = total_bytes {
            ensure!(
                (offset as u64)
                    .checked_add(size)
                    .is_some_and(|end| end <= total),
                "invalid_video_source"
            );
        }
        if &kind == b"ftyp" {
            ensure!(
                !file_type
                    && size >= header + 8
                    && (size - header).is_multiple_of(4)
                    && size <= CONTAINER_PROBE_BYTES as u64,
                "invalid_video_source"
            );
            file_type = true;
            if (offset as u64)
                .checked_add(size)
                .is_some_and(|end| end <= prefix.len() as u64)
            {
                content_type = Some(inspect_ftyp_box(&prefix[offset..offset + size as usize])?);
            } else {
                content_type = Some("video/mp4");
                break;
            }
        }
        if size32 == 0
            || (offset as u64)
                .checked_add(size)
                .is_none_or(|end| end > prefix.len() as u64)
        {
            break;
        }
        offset += size as usize;
    }
    Ok(content_type.unwrap_or("video/quicktime"))
}

/// Run [`wechat_media::inspect_video_container`] against a real `ftyp` box
/// paired with minimal synthetic `moov`/`mdat` boxes to validate brand framing
/// and resolve the canonical container media type.
fn inspect_ftyp_box(ftyp: &[u8]) -> Result<&'static str> {
    const SYNTHETIC_MOOV_MDAT: [u8; 32] = [
        0, 0, 0, 16, b'm', b'o', b'o', b'v', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, b'm', b'd', b'a',
        b't', 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut sample = Vec::with_capacity(ftyp.len() + SYNTHETIC_MOOV_MDAT.len());
    sample.extend_from_slice(ftyp);
    sample.extend_from_slice(&SYNTHETIC_MOOV_MDAT);
    wechat_media::inspect_video_container(&sample)
}

async fn emit_bounded_chunks(
    sink: &mut (impl ChannelsRangeSink + ?Sized),
    mut data: Vec<u8>,
) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    if data.len() <= STREAM_CHUNK_BYTES {
        return sink.chunk(data).await;
    }
    let mut rest = data.split_off(STREAM_CHUNK_BYTES);
    sink.chunk(data).await?;
    while rest.len() > STREAM_CHUNK_BYTES {
        let next = rest.split_off(STREAM_CHUNK_BYTES);
        sink.chunk(rest).await?;
        rest = next;
    }
    if !rest.is_empty() {
        sink.chunk(rest).await?;
    }
    Ok(())
}

struct ChannelsRangeAdapter<'a, S: ChannelsRangeSink + ?Sized> {
    media: &'a crate::ChannelsMedia,
    requested: Option<(u64, Option<u64>)>,
    prefix_skip: u64,
    remaining_skip: u64,
    sink: &'a mut S,
    stream: Option<ChannelsPrefixStream>,
    pending_head: Option<ChannelsRangeHead>,
    head_sent: bool,
    start_offset: u64,
    expected_bytes: Option<u64>,
    total_bytes: Option<u64>,
    received_bytes: u64,
    status: u16,
    raw_content_type: Option<String>,
    encoded_head: Vec<u8>,
    decoded_head: Vec<u8>,
    leading_buf: Vec<u8>,
    preserve_error: bool,
}

impl<S: ChannelsRangeSink + ?Sized> ChannelsRangeAdapter<'_, S> {
    fn facts(&self) -> ChannelsDownloadFacts {
        ChannelsDownloadFacts {
            advertised_bytes: self.media.file_size,
            advertised_cdn_bytes: self.media.cdn_file_size,
            content_length: self.expected_bytes,
            received_bytes: self.received_bytes,
            content_type: self.raw_content_type.clone(),
            encoded_box: channels_box_type(&self.encoded_head),
            decoded_box: channels_box_type(&self.decoded_head),
        }
    }

    fn is_complete_file_response(&self) -> bool {
        self.start_offset == 0
            && (self.status == 200
                || self
                    .total_bytes
                    .is_some_and(|total| total == self.received_bytes))
    }

    fn check_head(&mut self, head: &HttpResponseHead) -> Result<()> {
        match head.status {
            404 | 410 => {
                return Err(anyhow::Error::from(CdnHttpStatus {
                    status: head.status,
                })
                .context("channels_post_unavailable"));
            }
            416 => {
                return Err(anyhow::Error::from(CdnHttpStatus {
                    status: head.status,
                })
                .context("channels_range_not_satisfiable"));
            }
            200 | 206 => {}
            status => return Err(CdnHttpStatus { status }.into()),
        }
        let (content_type, content_length) = validate_channels_headers(head)?;
        let (start, end, total_bytes, expected_bytes, head_start, head_len) = if head.status == 206
        {
            let Some((req_start, req_end)) = self.requested else {
                anyhow::bail!("channels_download_failed");
            };
            let ranges = head.header_values("content-range");
            ensure!(ranges.len() == 1, "channels_download_failed");
            let (r_start, r_end, total) = parse_content_range(ranges[0])
                .ok_or_else(|| anyhow::anyhow!("channels_download_failed"))?;
            ensure!(r_start == req_start, "channels_download_failed");
            if let Some(req_end) = req_end {
                ensure!(r_end <= req_end, "channels_download_failed");
            }
            let expected = r_end
                .checked_sub(r_start)
                .and_then(|d| d.checked_add(1))
                .ok_or_else(|| anyhow::anyhow!("channels_download_failed"))?;
            if let Some(cl) = content_length {
                ensure!(cl == expected, "channels_download_failed");
            }
            let (head_start, head_len) = if self.prefix_skip > 0 {
                if r_end < self.prefix_skip {
                    if total.is_none_or(|t| self.prefix_skip >= t) {
                        anyhow::bail!("channels_range_not_satisfiable");
                    }
                    anyhow::bail!("channels_download_failed");
                }
                let visible = r_end
                    .checked_sub(self.prefix_skip)
                    .and_then(|d| d.checked_add(1))
                    .ok_or_else(|| anyhow::anyhow!("channels_download_failed"))?;
                (self.prefix_skip, Some(visible))
            } else {
                (r_start, Some(expected))
            };
            (
                r_start,
                Some(r_end),
                total,
                Some(expected),
                head_start,
                head_len,
            )
        } else {
            (
                0,
                content_length.and_then(|n| n.checked_sub(1)),
                content_length,
                content_length,
                0,
                content_length,
            )
        };
        self.status = head.status;
        self.start_offset = start;
        self.expected_bytes = expected_bytes;
        self.total_bytes = total_bytes;
        self.raw_content_type = content_type.clone();
        self.remaining_skip = if head.status == 206 {
            self.prefix_skip
        } else {
            0
        };
        if expected_bytes == Some(0) {
            return Err(ChannelsDownloadFailure {
                check: "empty",
                facts: self.facts(),
            }
            .into());
        }
        if start < CHANNELS_PREFIX_BYTES as u64 {
            self.stream = Some(channels_prefix_keystream(self.media.decode_key()));
        }
        self.pending_head = Some(ChannelsRangeHead {
            status: head.status,
            start: head_start,
            end,
            total_bytes,
            content_length: head_len,
            content_type: content_type.unwrap_or_else(|| "video/mp4".to_owned()),
        });
        Ok(())
    }

    async fn emit_after_skip(&mut self, mut data: Vec<u8>) -> Result<()> {
        if self.remaining_skip > 0 {
            let drop_len = usize::try_from(self.remaining_skip)
                .unwrap_or(usize::MAX)
                .min(data.len());
            self.remaining_skip -= drop_len as u64;
            if drop_len == data.len() {
                return Ok(());
            }
            data.drain(..drop_len);
        }
        emit_bounded_chunks(self.sink, data).await
    }

    async fn flush_validated_leading(&mut self, at_eof: bool) -> Result<()> {
        let detected = if at_eof && self.is_complete_file_response() {
            wechat_media::inspect_video_container(&self.leading_buf)
        } else {
            let allow_short_probe = at_eof
                && self
                    .requested
                    .is_some_and(|(s, e)| s == 0 && e.is_some_and(|end| end < 7));
            validate_leading_video_container(&self.leading_buf, self.total_bytes, allow_short_probe)
        };
        let detected = match detected {
            Ok(media_type) => media_type,
            Err(_) => {
                return Err(ChannelsDownloadFailure {
                    check: "container",
                    facts: self.facts(),
                }
                .into());
            }
        };
        if let Some(mut head) = self.pending_head.take() {
            if head.content_type == "application/octet-stream" {
                head.content_type = detected.to_owned();
            }
            self.sink.head(head).await?;
            self.head_sent = true;
        }
        let buffered = std::mem::take(&mut self.leading_buf);
        self.emit_after_skip(buffered).await
    }

    async fn accept(&mut self, piece: &[u8]) -> Result<()> {
        if piece.is_empty() {
            return Ok(());
        }
        let next_received = self
            .received_bytes
            .checked_add(piece.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("channels_download_failed"))?;
        if self.expected_bytes.is_some_and(|n| next_received > n) {
            self.received_bytes = next_received;
            return Err(ChannelsDownloadFailure {
                check: "length",
                facts: self.facts(),
            }
            .into());
        }
        let file_offset = self
            .start_offset
            .checked_add(self.received_bytes)
            .ok_or_else(|| anyhow::anyhow!("channels_download_failed"))?;
        if file_offset < 8 && self.encoded_head.len() < 8 {
            let start = usize::try_from(file_offset).unwrap_or(8);
            if start == self.encoded_head.len() {
                let wanted = (8 - self.encoded_head.len()).min(piece.len());
                self.encoded_head.extend_from_slice(&piece[..wanted]);
            }
        }
        let mut decoded = piece.to_vec();
        if let Some(stream) = &self.stream {
            apply_channels_prefix(&mut decoded, file_offset, stream);
        }
        if file_offset < 8 && self.decoded_head.len() < 8 {
            let start = usize::try_from(file_offset).unwrap_or(8);
            if start == self.decoded_head.len() {
                let wanted = (8 - self.decoded_head.len()).min(decoded.len());
                self.decoded_head.extend_from_slice(&decoded[..wanted]);
            }
        }
        self.received_bytes = next_received;

        if self.start_offset == 0 && !self.head_sent {
            self.leading_buf.extend_from_slice(&decoded);
            let complete_small = self
                .expected_bytes
                .is_some_and(|n| n <= CONTAINER_PROBE_BYTES as u64)
                && (self.status == 200 || self.total_bytes == self.expected_bytes);
            if !complete_small && self.leading_buf.len() >= CONTAINER_PROBE_BYTES {
                self.flush_validated_leading(false).await?;
            }
            return Ok(());
        }

        if !self.head_sent {
            if let Some(head) = self.pending_head.take() {
                self.sink.head(head).await?;
                self.head_sent = true;
            }
        }
        self.emit_after_skip(decoded).await
    }

    async fn finish(mut self) -> Result<ChannelsDownloadFacts> {
        let facts = self.facts();
        if self.received_bytes == 0 {
            return Err(ChannelsDownloadFailure {
                check: "empty",
                facts,
            }
            .into());
        }
        if self
            .expected_bytes
            .is_some_and(|n| n != self.received_bytes)
        {
            return Err(ChannelsDownloadFailure {
                check: "length",
                facts,
            }
            .into());
        }
        if !self.head_sent {
            if self.start_offset == 0 {
                self.flush_validated_leading(true).await?;
            } else if let Some(head) = self.pending_head.take() {
                self.sink.head(head).await?;
            }
        }
        Ok(self.facts())
    }
}

impl<S: ChannelsRangeSink + ?Sized> AsyncHttpBodySink for ChannelsRangeAdapter<'_, S> {
    fn head<'a>(&'a mut self, head: &'a HttpResponseHead) -> TransportFuture<'a, Result<()>> {
        let res = self.check_head(head).inspect_err(|_| {
            self.preserve_error = true;
        });
        Box::pin(std::future::ready(res))
    }

    fn chunk<'a>(&'a mut self, bytes: &'a [u8]) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            self.accept(bytes).await.inspect_err(|_| {
                self.preserve_error = true;
            })
        })
    }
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
    stream: ChannelsPrefixStream,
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
            return Err(CdnHttpStatus {
                status: head.status,
            }
            .into());
        }
        let (content_type, content_length) = validate_channels_headers(head)?;
        self.content_type = content_type;
        self.total = content_length;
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
#[path = "channels_video_tests.rs"]
mod tests;
