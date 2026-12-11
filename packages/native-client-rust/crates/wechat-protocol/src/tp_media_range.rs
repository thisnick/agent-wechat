//! Block-aligned AES-128-ECB byte-range reader for Enterprise WeChat (WeCom)
//! encrypted HTTPS media (`tp_media`).
use super::cdn_range::{
    build_variant_tag, decrypt_aligned_slice, validate_requested_range, CdnRangeProbe,
    RangeUnsupported, LARGE_RANGE_CHUNK_BYTES, RANGE_HEAD_PROBE_BYTES,
};
use super::*;
use crate::crypto::{aes_128_ecb_decrypt, aes_128_ecb_decrypt_no_pad};
use crate::CdnHttpStatus;

const TP_RANGE_TIMEOUT: Duration = Duration::from_secs(60);
const TP_USER_AGENT: &str = "MicroMessenger Client";

async fn fetch_tp_cipher_range(
    url: &url::Url,
    auth_key: &str,
    start: u64,
    end: u64,
    http: &dyn HttpTransport,
) -> Result<(u64, Vec<u8>)> {
    let max_bytes = usize::try_from(end - start + 1)?.max(RANGE_HEAD_PROBE_BYTES as usize);
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: url.clone(),
            headers: vec![
                ("Accept-Encoding".into(), "identity".into()),
                ("User-Agent".into(), TP_USER_AGENT.into()),
                ("authkey".into(), auth_key.to_owned()),
                ("Range".into(), format!("bytes={start}-{end}")),
            ],
            body: Vec::new(),
            timeout: TP_RANGE_TIMEOUT,
            max_response_bytes: max_bytes,
        })
        .await
        .map_err(|error| {
            if matches!(
                find_transport_error(&error),
                Some(TransportError::ResponseTooLarge)
            ) {
                return anyhow::Error::new(RangeUnsupported::new(
                    "WeCom CDN ignored Range with oversized body",
                ));
            }
            download_failure(
                &error,
                "tp_media_size_limit",
                "tp_media_dns_not_public",
                "tp_media_fetch_failed",
            )
        })?;
    for errno in response.header_values("x-errno") {
        ensure!(errno.trim() == "0", "tp_media_fetch_failed");
    }
    for encoding in response.header_values("content-encoding") {
        ensure!(
            encoding.trim().eq_ignore_ascii_case("identity"),
            "tp_media_encoding_refused"
        );
    }
    if response.status == 200 {
        if start == 0
            && !response.body.is_empty()
            && response.body.len().is_multiple_of(16)
            && response.body.len() as u64 <= end - start + 1
        {
            return Ok((response.body.len() as u64, response.body));
        }
        return Err(RangeUnsupported::new("WeCom CDN returned 200 OK instead of 206").into());
    }
    if response.status != 206 {
        anyhow::bail!(CdnHttpStatus {
            status: response.status
        });
    }
    let mut range_hdr = None;
    for raw in response.header_values("content-range") {
        ensure!(range_hdr.is_none(), "media_integrity_failed");
        range_hdr = Some(tp_media::parse_content_range(raw)?);
    }
    let (got_start, got_end, total) = range_hdr.ok_or_else(|| {
        anyhow::Error::new(RangeUnsupported::new("WeCom CDN 206 missing Content-Range"))
    })?;
    if got_start as u64 != start {
        return Err(RangeUnsupported::new(format!(
            "WeCom CDN returned start {got_start} for requested {start}"
        ))
        .into());
    }
    ensure!(
        total > 0
            && total.is_multiple_of(16)
            && got_end as u64 <= end
            && response.body.len() == got_end - got_start + 1
            && response.body.len().is_multiple_of(16),
        "media_integrity_failed"
    );
    Ok((total as u64, response.body))
}

/// Probe an Enterprise WeChat (WeCom) encrypted HTTPS media object to learn
/// its exact plaintext length and leading decrypted bytes without downloading
/// the full file.
pub async fn probe_tp_media_range_async(
    descriptor: &TpMediaDescriptor,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
) -> Result<CdnRangeProbe> {
    let url = validate_tp_media_url(&descriptor.url)?;
    validate_tp_auth_key(&descriptor.auth_key)?;
    ensure!(descriptor.aes_key.len() == 16, "media_metadata_invalid");
    if let Some(expiry) = descriptor.expires_at {
        ensure!(expiry > u64::from(clock.unix_time_secs()?), "media_expired");
    }
    let plaintext_limit = tp_media::plaintext_limit(descriptor.quality) as u64;
    let ciphertext_limit = (plaintext_limit / 16 + 1) * 16;

    let (total_cipher, data0) = fetch_tp_cipher_range(
        &url,
        &descriptor.auth_key,
        0,
        RANGE_HEAD_PROBE_BYTES - 1,
        http,
    )
    .await?;
    ensure!(total_cipher <= ciphertext_limit, "tp_media_size_limit");

    let (total_plain, head_bytes) = if data0.len() as u64 == total_cipher {
        let plain = aes_128_ecb_decrypt(&descriptor.aes_key, &data0)?;
        (plain.len() as u64, plain)
    } else {
        let head = aes_128_ecb_decrypt_no_pad(&descriptor.aes_key, &data0)?.to_vec();
        let eof_start = total_cipher - 16;
        let (total1, eof_ct) = fetch_tp_cipher_range(
            &url,
            &descriptor.auth_key,
            eof_start,
            total_cipher - 1,
            http,
        )
        .await?;
        ensure!(total1 == total_cipher, "media_integrity_failed");
        let unpadded = aes_128_ecb_decrypt(&descriptor.aes_key, &eof_ct)?;
        (eof_start + unpadded.len() as u64, head)
    };
    ensure!(
        total_plain > 0 && total_plain <= plaintext_limit,
        "tp_media_size_limit"
    );
    if descriptor.strict_size {
        if let Some(expected) = descriptor.expected_bytes {
            ensure!(total_plain == expected, "Advertised media size mismatch");
        }
    }
    let variant_tag = build_variant_tag("tp", total_cipher, total_plain, false, None, None);
    Ok(CdnRangeProbe {
        total_plaintext_bytes: total_plain,
        total_ciphertext_bytes: total_cipher,
        variant_tag,
        server_selected: false,
        substituted_filetype: None,
        server_md5: None,
        head_bytes,
    })
}

/// Stream one inclusive plaintext byte range `[start, end_inclusive]` of a
/// previously probed Enterprise WeChat (WeCom) encrypted HTTPS media object
/// into `sink`.
pub async fn stream_tp_media_range_async(
    descriptor: &TpMediaDescriptor,
    probe: &CdnRangeProbe,
    start: u64,
    end_inclusive: u64,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
) -> Result<u64> {
    let url = validate_tp_media_url(&descriptor.url)?;
    validate_tp_auth_key(&descriptor.auth_key)?;
    ensure!(descriptor.aes_key.len() == 16, "media_metadata_invalid");
    if let Some(expiry) = descriptor.expires_at {
        ensure!(expiry > u64::from(clock.unix_time_secs()?), "media_expired");
    }
    validate_requested_range(start, end_inclusive, probe.total_plaintext_bytes)?;

    let mut cursor = start;
    let mut emitted = 0u64;
    if cursor < probe.head_bytes.len() as u64 {
        let take_end = end_inclusive.min(probe.head_bytes.len() as u64 - 1);
        let slice = &probe.head_bytes[cursor as usize..=take_end as usize];
        sink.write_all(slice).await?;
        emitted += slice.len() as u64;
        cursor = take_end + 1;
    }
    while cursor <= end_inclusive {
        let cipher_start = cursor & !15;
        let wanted_cipher_end = ((end_inclusive | 15) + 1).min(probe.total_ciphertext_bytes) - 1;
        let chunk_cipher_end = (cipher_start + LARGE_RANGE_CHUNK_BYTES - 1).min(wanted_cipher_end);
        let (total, ct) = fetch_tp_cipher_range(
            &url,
            &descriptor.auth_key,
            cipher_start,
            chunk_cipher_end,
            http,
        )
        .await?;
        ensure!(
            total == probe.total_ciphertext_bytes,
            "CDN representation changed during transfer"
        );
        let plain = decrypt_aligned_slice(
            &descriptor.aes_key,
            &ct,
            cipher_start,
            probe.total_ciphertext_bytes,
            probe.total_plaintext_bytes,
        )?;
        let plain_end = cipher_start + plain.len() as u64;
        let slice_from = (cursor - cipher_start) as usize;
        let slice_to = (end_inclusive + 1).min(plain_end) - cipher_start;
        let out = &plain[slice_from..slice_to as usize];
        ensure!(!out.is_empty(), "CDN range made no progress");
        sink.write_all(out).await?;
        emitted += out.len() as u64;
        cursor += out.len() as u64;
    }
    sink.flush().await?;
    Ok(emitted)
}
