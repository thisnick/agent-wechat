//! Direct-HTTPS prefix-cached ISAAC-64 byte-range reader for regular Moments
//! videos, sharing prefix decryption and carrier types with [`super`].
use super::{
    decrypt_sns_prefix, find_cert_mismatch, SnsPinnedCarrier, SnsVideoRangeProbe,
    SNS_HTTPS_TIMEOUT, SNS_PREFIX_END,
};
use crate::media::{AsyncDownloadSink, RangeUnsupported};
use crate::moments::{SnsEncryption, SnsMediaKind, SnsMediaSource, MAX_SNS_VIDEO_BYTES};
use crate::transport::{HttpMethod, HttpRequest, HttpResponse, HttpTransport, TransportError};
use crate::CdnHttpStatus;
use anyhow::{ensure, Result};
use wechat_media::channels::CHANNELS_PREFIX_BYTES;

use super::super::download::SLICE_BYTES;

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

fn single_content_range(response: &HttpResponse) -> Result<&str> {
    let values = response.header_values("content-range");
    match values.as_slice() {
        [only] => Ok(*only),
        [] => Err(RangeUnsupported::new("Moments HTTPS 206 missing Content-Range").into()),
        _ => anyhow::bail!("moments_media_integrity_failed"),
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
            let (got_start, got_end, total) =
                parse_https_content_range(single_content_range(&response)?)?;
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
        let slice_end = (cursor + SLICE_BYTES - 1).min(end_inclusive);
        let response =
            https_range_get(http, url.clone(), cursor, slice_end, SLICE_BYTES as usize).await?;
        if response.status == 200 {
            return Err(
                RangeUnsupported::new("Moments HTTPS returned 200 OK for mid-file Range").into(),
            );
        }
        if response.status != 206 {
            return Err(anyhow::Error::new(CdnHttpStatus {
                status: response.status,
            })
            .context("moments_media_download_failed"));
        }
        let (got_start, got_end, total) =
            parse_https_content_range(single_content_range(&response)?)?;
        if got_start != cursor {
            return Err(RangeUnsupported::new(format!(
                "Moments HTTPS returned start {got_start} for requested {cursor}"
            ))
            .into());
        }
        ensure!(
            total == probe.total_bytes
                && got_end <= slice_end
                && response.body.len() as u64 == got_end - got_start + 1,
            "moments_media_integrity_failed"
        );
        let enc = SnsEncryption::from_headers(SnsMediaKind::Video, |name| {
            response.header(name).map(str::to_owned)
        });
        if enc != SnsEncryption::None {
            return Err(RangeUnsupported::new(format!(
                "Moments HTTPS returned encrypted bytes at offset {cursor}"
            ))
            .into());
        }
        ensure!(
            !response.body.is_empty(),
            "Moments HTTPS range made no progress"
        );
        sink.write_all(&response.body).await?;
        emitted += response.body.len() as u64;
        cursor += response.body.len() as u64;
    }
    sink.flush().await?;
    Ok(emitted)
}
