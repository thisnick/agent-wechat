//! Direct-HTTPS prefix-cached ISAAC-64 byte-range reader for regular Moments
//! videos, sharing prefix decryption and carrier types with [`super`].
use super::{
    decrypt_sns_prefix, find_cert_mismatch, SnsPinnedCarrier, SnsVideoRangeProbe,
    SNS_HTTPS_TIMEOUT, SNS_PREFIX_END,
};
use crate::media::{AsyncDownloadSink, RangeUnsupported};
use crate::moments::{SnsEncryption, SnsMediaKind, SnsMediaSource, MAX_SNS_VIDEO_BYTES};
use crate::transport::{
    AsyncHttpBodySink, HttpMethod, HttpRequest, HttpResponse, HttpResponseHead, HttpTransport,
    TransportError, TransportFuture,
};
use crate::CdnHttpStatus;
use anyhow::{ensure, Result};
use std::time::Duration;
use wechat_media::channels::CHANNELS_PREFIX_BYTES;

fn map_sns_https_error(error: anyhow::Error) -> anyhow::Error {
    if RangeUnsupported::find(&error).is_some() {
        return error;
    }
    if let Some(mismatch) = find_cert_mismatch(&error) {
        return anyhow::Error::new(mismatch).context("moments_media_certificate_mismatch");
    }
    let code = match crate::transport::find_transport_error(&error) {
        Some(TransportError::ResponseTooLarge) => {
            return anyhow::Error::new(RangeUnsupported::new(
                "Moments HTTPS host ignored Range with oversized response",
            ));
        }
        Some(TransportError::DestinationNotAllowed) => "moments_media_source_not_allowed",
        _ => "moments_media_download_failed",
    };
    error.context(code)
}

fn stream_timeout_for(expected_bytes: u64) -> Duration {
    // At least two minutes, plus one second per MiB, capped at thirty minutes.
    Duration::from_secs((120 + expected_bytes / (1024 * 1024)).min(30 * 60))
}

fn parse_https_content_range(value: &str) -> Result<(u64, u64, u64)> {
    let trimmed = value.trim();
    let rest = trimmed
        .as_bytes()
        .get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case(b"bytes "))
        .map(|_| &trimmed[6..])
        .ok_or_else(|| anyhow::anyhow!("moments_media_integrity_failed"))?;
    let (span, total_str) = rest
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("moments_media_integrity_failed"))?;
    let (start_str, end_str) = span
        .split_once('-')
        .ok_or_else(|| anyhow::anyhow!("moments_media_integrity_failed"))?;
    let start: u64 = start_str
        .parse()
        .map_err(|_| anyhow::anyhow!("moments_media_integrity_failed"))?;
    let end: u64 = end_str
        .parse()
        .map_err(|_| anyhow::anyhow!("moments_media_integrity_failed"))?;
    let total: u64 = total_str
        .parse()
        .map_err(|_| anyhow::anyhow!("moments_media_integrity_failed"))?;
    ensure!(
        start <= end && end < total && total <= MAX_SNS_VIDEO_BYTES as u64,
        "moments_media_integrity_failed"
    );
    Ok((start, end, total))
}

async fn https_range_get(
    http: &dyn HttpTransport,
    url: url::Url,
    start: u64,
    end: u64,
    max_response_bytes: usize,
) -> Result<HttpResponse> {
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Get,
            url,
            headers: vec![
                ("Accept".into(), "*/*".into()),
                ("Accept-Encoding".into(), "identity".into()),
                ("User-Agent".into(), "MicroMessenger Client".into()),
                ("Range".into(), format!("bytes={start}-{end}")),
            ],
            body: Vec::new(),
            timeout: SNS_HTTPS_TIMEOUT,
            max_response_bytes,
        })
        .await
        .map_err(map_sns_https_error)?;
    ensure!(
        response
            .header_values("content-encoding")
            .into_iter()
            .all(|v| v.trim().eq_ignore_ascii_case("identity")),
        "moments_media_integrity_failed"
    );
    Ok(response)
}

fn single_content_range<'a>(values: &[&'a str]) -> Result<&'a str> {
    match values {
        [only] => Ok(*only),
        [] => Err(RangeUnsupported::new("Moments HTTPS 206 missing Content-Range").into()),
        _ => anyhow::bail!("moments_media_integrity_failed"),
    }
}

struct SnsHttpsRangeAdapter<'a, S: AsyncDownloadSink + ?Sized> {
    cursor: u64,
    end_inclusive: u64,
    total_bytes: u64,
    expected_body: u64,
    received: u64,
    sink: &'a mut S,
    preserve_error: bool,
}

impl<S: AsyncDownloadSink + ?Sized> SnsHttpsRangeAdapter<'_, S> {
    fn check_head(&mut self, head: &HttpResponseHead) -> Result<()> {
        ensure!(
            head.header_values("content-encoding")
                .into_iter()
                .all(|v| v.trim().eq_ignore_ascii_case("identity")),
            "moments_media_integrity_failed"
        );
        if head.status == 200 {
            return Err(
                RangeUnsupported::new("Moments HTTPS returned 200 OK for mid-file Range").into(),
            );
        }
        if head.status != 206 {
            return Err(anyhow::Error::new(CdnHttpStatus {
                status: head.status,
            })
            .context("moments_media_download_failed"));
        }
        let values = head.header_values("content-range");
        let (got_start, got_end, total) =
            parse_https_content_range(single_content_range(&values)?)?;
        if got_start != self.cursor {
            return Err(RangeUnsupported::new(format!(
                "Moments HTTPS returned start {got_start} for requested {}",
                self.cursor
            ))
            .into());
        }
        ensure!(
            total == self.total_bytes && got_end <= self.end_inclusive,
            "moments_media_integrity_failed"
        );
        let expected_body = got_end - got_start + 1;
        if let Some(content_length) = head
            .content_length()
            .map_err(|_| anyhow::anyhow!("moments_media_integrity_failed"))?
        {
            ensure!(
                content_length == expected_body,
                "moments_media_integrity_failed"
            );
        }
        let enc = SnsEncryption::from_headers(SnsMediaKind::Video, |name| {
            head.header(name).map(str::to_owned)
        });
        if enc != SnsEncryption::None {
            return Err(RangeUnsupported::new(format!(
                "Moments HTTPS returned encrypted bytes at offset {}",
                self.cursor
            ))
            .into());
        }
        self.expected_body = expected_body;
        Ok(())
    }
}

impl<S: AsyncDownloadSink + ?Sized> AsyncHttpBodySink for SnsHttpsRangeAdapter<'_, S> {
    fn head<'a>(&'a mut self, head: &'a HttpResponseHead) -> TransportFuture<'a, Result<()>> {
        let res = self.check_head(head).inspect_err(|_| {
            self.preserve_error = true;
        });
        Box::pin(std::future::ready(res))
    }

    fn chunk<'a>(&'a mut self, bytes: &'a [u8]) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            let len = bytes.len() as u64;
            if len > self.expected_body.saturating_sub(self.received) {
                self.preserve_error = true;
                anyhow::bail!("moments_media_integrity_failed");
            }
            if let Err(err) = self.sink.write_all(bytes).await {
                self.preserve_error = true;
                return Err(err);
            }
            self.received += len;
            Ok(())
        })
    }
}

/// Probe a regular Moments video over direct HTTPS (`Range: bytes=0-131071`),
/// decrypting and caching the 128 KiB prefix so non-zero in-prefix ranges never
/// suffer from the server-side `xor_from_0` quirk.
pub async fn probe_sns_video_range_https(
    source: &SnsMediaSource,
    http: &dyn HttpTransport,
) -> Result<SnsVideoRangeProbe> {
    ensure!(
        source.kind == SnsMediaKind::Video,
        "Expected Moments video source"
    );
    let (url, key) = source.request()?;
    let response =
        https_range_get(http, url.clone(), 0, SNS_PREFIX_END, CHANNELS_PREFIX_BYTES).await?;
    let enc = SnsEncryption::from_headers(SnsMediaKind::Video, |name| {
        response.header(name).map(str::to_owned)
    });
    let total = match response.status {
        206 => {
            let values = response.header_values("content-range");
            let (got_start, got_end, total) =
                parse_https_content_range(single_content_range(&values)?)?;
            if got_start != 0 {
                return Err(RangeUnsupported::new(format!(
                    "Moments HTTPS returned start {got_start} for requested 0"
                ))
                .into());
            }
            ensure!(
                response.body.len() as u64 == got_end - got_start + 1,
                "moments_media_integrity_failed"
            );
            total
        }
        200 => {
            ensure!(
                !response.body.is_empty() && response.body.len() <= CHANNELS_PREFIX_BYTES,
                RangeUnsupported::new("Moments HTTPS returned 200 OK instead of 206")
            );
            response.body.len() as u64
        }
        status => {
            return Err(anyhow::Error::new(CdnHttpStatus { status })
                .context("moments_media_download_failed"));
        }
    };
    let (prefix_plain, prefix_encrypted) = decrypt_sns_prefix(response.body, total, enc, key)?;
    Ok(SnsVideoRangeProbe {
        total_bytes: total,
        content_type: "video/mp4".into(),
        variant_tag: format!("sns-https-{total}"),
        prefix_plain,
        prefix_encrypted,
        carrier: SnsPinnedCarrier::Https {
            url: url.to_string(),
        },
    })
}

/// Stream one inclusive plaintext byte range `[start, end_inclusive]` of a
/// regular Moments video over direct HTTPS, using `probe.prefix_plain` for
/// bytes inside `[0, 128 KiB)` and HTTPS `Range` requests for bytes beyond.
pub async fn stream_sns_video_range_https(
    source: &SnsMediaSource,
    probe: &SnsVideoRangeProbe,
    start: u64,
    end_inclusive: u64,
    http: &dyn HttpTransport,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
) -> Result<u64> {
    ensure!(
        probe.total_bytes > 0 && start <= end_inclusive && end_inclusive < probe.total_bytes,
        "Invalid Moments video byte range"
    );
    let url = match &probe.carrier {
        SnsPinnedCarrier::Https { url } => url::Url::parse(url)?,
        SnsPinnedCarrier::Cdn { .. } => source.request()?.0,
    };
    let mut cursor = start;
    let mut emitted = 0u64;
    if cursor < probe.prefix_plain.len() as u64 {
        let take_end = end_inclusive.min(probe.prefix_plain.len() as u64 - 1);
        let slice = &probe.prefix_plain[cursor as usize..=take_end as usize];
        sink.write_all(slice).await?;
        emitted += slice.len() as u64;
        cursor = take_end + 1;
    }
    while cursor <= end_inclusive {
        let requested_len = end_inclusive - cursor + 1;
        let request = HttpRequest {
            method: HttpMethod::Get,
            url: url.clone(),
            headers: vec![
                ("Accept".into(), "*/*".into()),
                ("Accept-Encoding".into(), "identity".into()),
                ("User-Agent".into(), "MicroMessenger Client".into()),
                ("Range".into(), format!("bytes={cursor}-{end_inclusive}")),
            ],
            body: Vec::new(),
            timeout: stream_timeout_for(requested_len),
            // Let `SnsHttpsRangeAdapter::head` inspect status/Content-Range/Content-Length
            // before any body bytes are read, so small-range HTTP 4xx/5xx error bodies and
            // oversized 206 bodies classify accurately instead of tripping ResponseTooLarge.
            max_response_bytes: usize::MAX,
        };
        let mut adapter = SnsHttpsRangeAdapter {
            cursor,
            end_inclusive,
            total_bytes: probe.total_bytes,
            expected_body: 0,
            received: 0,
            sink,
            preserve_error: false,
        };
        match http.send_streaming_async(request, &mut adapter).await {
            Ok(_) => {}
            Err(error) if adapter.preserve_error => return Err(error),
            Err(error) => return Err(map_sns_https_error(error)),
        }
        ensure!(
            adapter.received > 0 && adapter.received == adapter.expected_body,
            "moments_media_integrity_failed"
        );
        emitted += adapter.received;
        cursor += adapter.received;
    }
    sink.flush().await?;
    Ok(emitted)
}
