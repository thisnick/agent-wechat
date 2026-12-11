//! Prefix-cached ISAAC-64 byte-range reader for regular Moments videos over
//! Mars `0xAB` command `10005` (TLS on 443 with SNI `wxapp.tc.qq.com`) and
//! direct HTTPS hosts.
//!
//! Live CDN probes establish that both `cmd = 10005` and direct Moments HTTPS
//! accept out-of-order mid-file and end-of-file byte ranges (`X-enclen = 0` at
//! offsets `>= 128 KiB`), while non-zero ranges starting inside `[0, 128 KiB)`
//! are XORed by the CDN from keystream index 0 (the same prefix quirk as
//! Channels videos). Probing `0..=131_071` once captures the decrypted 128 KiB
//! prefix, exact total size, and pinned `X-snsvideoflag`/`X-snsvideoticket`
//! representation so `HEAD` and every `GET` range stay byte-consistent.
#[path = "sns_range_https.rs"]
mod https;

pub use https::{probe_sns_video_range_https, stream_sns_video_range_https};

use super::download::{
    encryption, exchange_on, text, verdict, Verdict, IO_TIMEOUT, MAX_REDIRECTS,
    MAX_RETRIES_PER_RANGE, MAX_RETRY_WAIT, REDIRECT_ASK_FROM, SLICE_BYTES, SNS_DOWNLOAD_CMD,
};
use super::link::Link;
use super::route::SnsCdnRoute;
use super::wire::{frame_header_for, put_field};
use super::*;
use crate::media::{CdnFields, RangeUnsupported};
use crate::moments::{SnsEncryption, SnsMediaKind, SnsMediaSource, MAX_SNS_VIDEO_BYTES};
use crate::transport::{
    AsyncByteStream, CertificateNameMismatch, Clock, HttpTransport, StreamTransport,
    TransportFuture,
};
use std::collections::BTreeMap;
use wechat_media::channels::CHANNELS_PREFIX_BYTES;
use wechat_media::isaac64::Isaac64Keystream;

const SNS_PREFIX_END: u64 = CHANNELS_PREFIX_BYTES as u64 - 1;
const SNS_HTTPS_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const SNS_RANGE_CONCURRENCY: usize = 4;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum SnsPinnedCarrier {
    Cdn {
        flag: Option<Vec<u8>>,
        ticket: Option<Vec<u8>>,
        video_format: Option<Vec<u8>>,
        redirect_ips: Option<Vec<Ipv4Addr>>,
    },
    Https {
        url: String,
    },
}

/// Verified geometry, pinned variant state and decrypted 128 KiB prefix from
/// probing a regular Moments video before streaming byte ranges.
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq)]
pub struct SnsVideoRangeProbe {
    /// Exact plaintext byte length of the video.
    pub total_bytes: u64,
    /// Canonical media type (`"video/mp4"`).
    pub content_type: String,
    /// Stable variant fingerprint across `HEAD` and `GET` range requests.
    pub variant_tag: String,
    /// Decrypted plaintext covering `[0, min(total_bytes, 131_072))`.
    pub prefix_plain: Vec<u8>,
    /// Whether the CDN reported prefix encryption (`X-encflag != 0`).
    pub prefix_encrypted: bool,
    pub(crate) carrier: SnsPinnedCarrier,
}

impl std::fmt::Debug for SnsVideoRangeProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let carrier = match &self.carrier {
            SnsPinnedCarrier::Cdn { .. } => "cdn",
            SnsPinnedCarrier::Https { .. } => "https",
        };
        f.debug_struct("SnsVideoRangeProbe")
            .field("total_bytes", &self.total_bytes)
            .field("content_type", &self.content_type)
            .field("variant_tag", &self.variant_tag)
            .field("prefix_plain_len", &self.prefix_plain.len())
            .field("prefix_encrypted", &self.prefix_encrypted)
            .field("carrier", &carrier)
            .finish()
    }
}

struct SnsRangeSession<'a> {
    link: Link<'a>,
    route: &'a SnsCdnRoute,
    url: String,
    task: u64,
    ips: Vec<Ipv4Addr>,
    route_ips: bool,
    stream: Option<(Box<dyn AsyncByteStream>, usize)>,
    flag: Option<Vec<u8>>,
    ticket: Option<Vec<u8>>,
    video_format: Option<Vec<u8>>,
    last_retcode: i64,
    attempt: u32,
    last_ip: Option<Ipv4Addr>,
    redirect_fail: u32,
    redirects: u32,
    allow_http_redirect: bool,
}

enum SnsRangeStep {
    Bytes {
        total: u64,
        bytes: Vec<u8>,
        encryption: SnsEncryption,
    },
    HttpsRedirect(String),
}

impl<'a> SnsRangeSession<'a> {
    fn new(
        streams: &'a dyn StreamTransport,
        route: &'a SnsCdnRoute,
        url: String,
        pinned: Option<&SnsPinnedCarrier>,
    ) -> Result<Self> {
        let (flag, ticket, video_format, redirect_ips, allow_http_redirect) = match pinned {
            Some(SnsPinnedCarrier::Cdn {
                flag,
                ticket,
                video_format,
                redirect_ips,
            }) => (
                flag.clone(),
                ticket.clone(),
                video_format.clone(),
                redirect_ips.clone(),
                false,
            ),
            _ => (None, None, None, None, true),
        };
        let route_ips = redirect_ips.is_none();
        let ips = redirect_ips.unwrap_or_else(|| route.config.server_ips.clone());
        Ok(Self {
            link: Link::download(streams, route, IO_TIMEOUT),
            route,
            url,
            task: u64::from_le_bytes(crate::crypto::random::<8>()?),
            ips,
            route_ips,
            stream: None,
            flag,
            ticket,
            video_format,
            last_retcode: 0,
            attempt: 1,
            last_ip: None,
            redirect_fail: if allow_http_redirect { 0 } else { 1 },
            redirects: 0,
            allow_http_redirect,
        })
    }

    async fn fetch_range(
        &mut self,
        start: u64,
        end: u64,
        clock: &dyn Clock,
    ) -> Result<SnsRangeStep> {
        let mut retries = 0u32;
        self.attempt = 1;
        loop {
            let reply = match self.exchange(start, end).await {
                Ok(reply) => reply,
                Err(_) if retries < MAX_RETRIES_PER_RANGE => {
                    retries += 1;
                    self.drop_connection();
                    continue;
                }
                Err(error) => return Err(error),
            };
            let (fields, data) = reply;
            self.remember(&fields)?;
            match verdict(&fields)? {
                Verdict::Success => {
                    let total = u64::try_from(integer(&fields, "totalsize")?)?;
                    let from = u64::try_from(integer(&fields, "rangestart")?)?;
                    let to = u64::try_from(integer(&fields, "rangeend")?)?;
                    ensure!(
                        total > 0 && total <= MAX_SNS_VIDEO_BYTES as u64,
                        "Moments CDN file size {total} out of bounds"
                    );
                    if from != start {
                        return Err(RangeUnsupported::new(format!(
                            "Moments CDN returned rangestart {from} for requested {start}"
                        ))
                        .into());
                    }
                    ensure!(
                        to >= from
                            && to <= end.max(from)
                            && to < total
                            && data.len() as u64 == to - from + 1,
                        "Moments CDN reply range {from}-{to} for {start}-{end}"
                    );
                    let enc = if integer(&fields, "x-enc").unwrap_or(0) != 0 {
                        SnsEncryption::Whole
                    } else {
                        encryption(&fields)
                    };
                    return Ok(SnsRangeStep::Bytes {
                        total,
                        bytes: data,
                        encryption: enc,
                    });
                }
                Verdict::RedirectUrl(url) => {
                    self.redirects += 1;
                    ensure!(
                        self.redirects <= MAX_REDIRECTS,
                        "Too many Moments CDN redirects"
                    );
                    if self.allow_http_redirect && url.starts_with("https://") {
                        return Ok(SnsRangeStep::HttpsRedirect(url));
                    }
                    self.redirect_fail += 1;
                }
                Verdict::PrivateRedirect(ips) => {
                    self.redirects += 1;
                    ensure!(
                        self.redirects <= MAX_REDIRECTS,
                        "Too many Moments CDN redirects"
                    );
                    self.close().await;
                    self.ips = ips;
                    self.route_ips = false;
                }
                Verdict::RouteStale => return Err(anyhow::Error::new(SnsRouteStale)),
                Verdict::Retry(wait) if retries < MAX_RETRIES_PER_RANGE => {
                    retries += 1;
                    self.drop_connection();
                    clock.sleep(wait.min(MAX_RETRY_WAIT)).await;
                }
                Verdict::Retry(_) | Verdict::Refused => {
                    let code = i32::try_from(self.last_retcode).unwrap_or(i32::MIN);
                    if start > 0 {
                        return Err(RangeUnsupported::new(format!(
                            "Moments CDN refused range offset {start} with retcode {code}"
                        ))
                        .into());
                    }
                    return Err(
                        crate::ServiceRejected::new(crate::Service::CdnDownload, code).into(),
                    );
                }
            }
        }
    }

    fn remember(&mut self, fields: &CdnFields) -> Result<()> {
        self.last_retcode = integer(fields, "retcode")?;
        if let Some(flag) = fields.get("x-snsvideoflag").filter(|v| !v.is_empty()) {
            self.flag = Some(flag.clone());
        }
        if let Some(ticket) = fields.get("x-snsvideoticket").filter(|v| !v.is_empty()) {
            self.ticket = Some(ticket.clone());
        }
        if let Some(format) = fields.get("videoformat").filter(|v| !v.is_empty()) {
            self.video_format = Some(format.clone());
        }
        Ok(())
    }

    async fn exchange(&mut self, start: u64, end: u64) -> Result<(CdnFields, Vec<u8>)> {
        if self.stream.is_none() {
            let (stream, index) = self.link.open(&self.ips).await?;
            self.stream = Some((stream, index));
        }
        let index = self.stream.as_ref().map_or(0, |(_, index)| *index);
        let sequence = next_sequence();
        let frame = self.build_request(start, end, sequence, index)?;
        let ip = self.ips[index];
        let (stream, _) = self
            .stream
            .as_mut()
            .context("Moments CDN connection closed")?;
        exchange_on(&mut **stream, &frame, sequence)
            .await
            .with_context(|| format!("Moments video range from {ip}:443 ({})", self.route))
    }

    fn build_request(&self, start: u64, end: u64, sequence: u32, index: usize) -> Result<Vec<u8>> {
        let c = &self.route.config;
        let (province, city, isp) = self.route.location();
        let mut body = Vec::new();
        let mut put = |key: &str, value: &[u8]| put_field(&mut body, key, value);
        put("ver", &text(c.version));
        put("weixinnum", &text(c.uin));
        put("province", &text(province));
        put("city", &text(city));
        put("isp", &text(isp));
        put("seq", &text(sequence));
        put("clientversion", &text(c.client_version));
        put("clientostype", c.client_os_type.as_bytes());
        put("authkey", &c.auth_key);
        put("nettype", b"1");
        put("acceptdupack", b"1");
        put("scene", b"");
        put("url", self.url.as_bytes());
        put("rangestart", &text(start));
        put("rangeend", &text(end));
        put("taskid", &text(self.task));
        if self.attempt >= 2 {
            put("retrycnt", &text(self.attempt - 1));
            if let Some(ip) = self.last_ip {
                put("lastip", ip.to_string().as_bytes());
            }
        }
        put("lastretcode", &text(self.last_retcode));
        if self.route_ips && index < 4 {
            put("ipseq", &text(index));
        }
        put("redirect", b"1");
        put("redirectfail", &text(self.redirect_fail));
        put(
            "redirect_type",
            if self.redirects == 0 { b"1" } else { b"0" },
        );
        put(
            "lastvideoformat",
            self.video_format.as_deref().unwrap_or(b"1"),
        );
        put("videoformat", b"1");
        if self.allow_http_redirect
            && (start == 0 || start >= REDIRECT_ASK_FROM)
            && self.redirects == 0
        {
            put("redirectcdntype", b"3");
        }
        if start == 0 {
            put("is_ztc_access", b"0");
        }
        put("X-snsvideoflag", self.flag.as_deref().unwrap_or(b"V1"));
        if let Some(ticket) = &self.ticket {
            put("X-snsvideoticket", ticket);
        }
        let body_len = u32::try_from(body.len())?;
        let mut frame =
            frame_header_for(SNS_DOWNLOAD_CMD, body_len, u32::try_from(c.uin)?)?.to_vec();
        frame.extend_from_slice(&body);
        Ok(frame)
    }

    fn drop_connection(&mut self) {
        if let Some((_, index)) = self.stream.take() {
            self.last_ip = self.ips.get(index).copied();
        }
        self.attempt += 1;
    }

    async fn close(&mut self) {
        if let Some((mut stream, _)) = self.stream.take() {
            let _ = stream.close().await;
        }
    }
}

fn decrypt_sns_prefix(
    mut data: Vec<u8>,
    total: u64,
    enc: SnsEncryption,
    key: u64,
) -> Result<(Vec<u8>, bool)> {
    let expected_prefix = total.min(CHANNELS_PREFIX_BYTES as u64) as usize;
    let encrypted = match enc {
        SnsEncryption::None => false,
        SnsEncryption::Prefix(enc_len) => {
            if enc_len > CHANNELS_PREFIX_BYTES {
                return Err(RangeUnsupported::new(format!(
                    "Moments encrypted prefix {enc_len} exceeds 128 KiB window"
                ))
                .into());
            }
            if data.len() < expected_prefix.min(enc_len) {
                return Err(RangeUnsupported::new(
                    "Moments CDN returned truncated encrypted prefix",
                )
                .into());
            }
            ensure!(key != 0, "moments_media_key_missing");
            let count = enc_len.min(data.len());
            Isaac64Keystream::new(key).apply(&mut data[..count]);
            true
        }
        SnsEncryption::Whole => {
            if total > CHANNELS_PREFIX_BYTES as u64 || data.len() as u64 != total {
                return Err(RangeUnsupported::new(
                    "Moments video uses whole-file ISAAC-64 encryption beyond 128 KiB",
                )
                .into());
            }
            ensure!(key != 0, "moments_media_key_missing");
            Isaac64Keystream::new(key).apply(&mut data);
            true
        }
    };
    ensure!(
        data.len() >= 12 && &data[4..8] == b"ftyp",
        "moments_media_integrity_failed"
    );
    Ok((data, encrypted))
}

fn find_cert_mismatch(error: &anyhow::Error) -> Option<CertificateNameMismatch> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<CertificateNameMismatch>())
        .cloned()
}

fn map_sns_cdn_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<SnsRouteStale>().is_some() || RangeUnsupported::find(&error).is_some() {
        return error;
    }
    if let Some(mismatch) = find_cert_mismatch(&error) {
        return anyhow::Error::new(mismatch).context("moments_media_certificate_mismatch");
    }
    error.context("moments_media_download_failed")
}

fn cdn_variant_tag(total: u64, flag: Option<&[u8]>, video_format: Option<&[u8]>) -> String {
    let clean = |bytes: Option<&[u8]>| -> String {
        bytes
            .and_then(|v| std::str::from_utf8(v).ok())
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("default")
            .to_owned()
    };
    format!("sns-cdn-{total}-{}-{}", clean(flag), clean(video_format))
}

/// Probe a regular Moments video over Mars `0xAB` command `10005` (TLS),
/// fetching and decrypting the `[0, min(total, 128 KiB))` prefix and pinning
/// the returned variant metadata (`X-snsvideoflag`, `X-snsvideoticket`,
/// `videoformat`, or an accepted `https://` redirect URL).
pub async fn probe_sns_video_range_cdn(
    routes: &SnsCdnRoutes,
    source: &SnsMediaSource,
    streams: &dyn StreamTransport,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
) -> Result<SnsVideoRangeProbe> {
    ensure!(
        source.kind == SnsMediaKind::Video
            && sns_download_carrier(routes, source, SnsDownloadTarget::Video)
                == SnsDownloadCarrier::Cdn,
        "No Moments CDN download route over TLS for this address"
    );
    let route = routes
        .download(SnsDownloadTarget::Video)
        .context("No Moments CDN download route")?;
    let (_, key) = source.request()?;
    let mut session = SnsRangeSession::new(streams, route, source.cdn_url()?, None)?;
    let result = async {
        loop {
            match session
                .fetch_range(0, SNS_PREFIX_END, clock)
                .await
                .map_err(map_sns_cdn_error)?
            {
                SnsRangeStep::HttpsRedirect(redirect_url) => {
                    let redirected = SnsMediaSource {
                        kind: SnsMediaKind::Video,
                        url: redirect_url,
                        key: 0,
                        enc_idx: 0,
                        token: String::new(),
                        enc_key: (key != 0).then_some(key),
                        md5: source.md5.clone(),
                    };
                    if let Ok(probe) = probe_sns_video_range_https(&redirected, http).await {
                        return Ok(probe);
                    }
                    session.allow_http_redirect = false;
                    session.redirect_fail += 1;
                }
                SnsRangeStep::Bytes {
                    total,
                    bytes,
                    encryption: enc,
                } => {
                    let (prefix_plain, prefix_encrypted) =
                        decrypt_sns_prefix(bytes, total, enc, key)?;
                    let variant_tag = cdn_variant_tag(
                        total,
                        session.flag.as_deref(),
                        session.video_format.as_deref(),
                    );
                    let redirect_ips = (!session.route_ips).then(|| session.ips.clone());
                    return Ok(SnsVideoRangeProbe {
                        total_bytes: total,
                        content_type: "video/mp4".into(),
                        variant_tag,
                        prefix_plain,
                        prefix_encrypted,
                        carrier: SnsPinnedCarrier::Cdn {
                            flag: session.flag.clone(),
                            ticket: session.ticket.clone(),
                            video_format: session.video_format.clone(),
                            redirect_ips,
                        },
                    });
                }
            }
        }
    }
    .await;
    session.close().await;
    result
}

type SnsWorkerOutcome<'a> = (SnsRangeSession<'a>, u64, u64, Result<SnsRangeStep>);

async fn run_sns_slice<'a>(
    mut session: SnsRangeSession<'a>,
    start: u64,
    end: u64,
    clock: &'a dyn Clock,
) -> SnsWorkerOutcome<'a> {
    let outcome = session.fetch_range(start, end, clock).await;
    (session, start, end, outcome)
}

async fn poll_sns_workers<'a>(
    in_flight: &mut [TransportFuture<'a, SnsWorkerOutcome<'a>>],
) -> Vec<(usize, SnsWorkerOutcome<'a>)> {
    std::future::poll_fn(|cx| {
        let mut completed = Vec::new();
        for (index, future) in in_flight.iter_mut().enumerate() {
            if let std::task::Poll::Ready(output) = future.as_mut().poll(cx) {
                completed.push((index, output));
            }
        }
        if completed.is_empty() {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(completed)
        }
    })
    .await
}

#[allow(clippy::too_many_arguments)]
async fn stream_sns_cdn_pipelined(
    route: &SnsCdnRoute,
    cdn_url: String,
    probe: &SnsVideoRangeProbe,
    mut cursor: u64,
    end_inclusive: u64,
    streams: &dyn StreamTransport,
    clock: &dyn Clock,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
) -> Result<u64> {
    let slices_needed = usize::try_from((end_inclusive - cursor + 1).div_ceil(SLICE_BYTES))
        .unwrap_or(SNS_RANGE_CONCURRENCY);
    let mut concurrency = slices_needed.clamp(1, SNS_RANGE_CONCURRENCY);
    let mut idle_sessions = Vec::with_capacity(concurrency);
    for _ in 0..concurrency {
        idle_sessions.push(SnsRangeSession::new(
            streams,
            route,
            cdn_url.clone(),
            Some(&probe.carrier),
        )?);
    }

    let mut emitted = 0u64;
    let mut next_dispatch = cursor;
    let mut in_flight: Vec<TransportFuture<'_, SnsWorkerOutcome<'_>>> = Vec::new();
    let mut ready: BTreeMap<u64, (u64, Result<SnsRangeStep>)> = BTreeMap::new();

    let result: Result<u64> = async {
        while cursor <= end_inclusive {
            while next_dispatch <= end_inclusive
                && in_flight.len() + ready.len() < concurrency
                && !idle_sessions.is_empty()
            {
                let session = idle_sessions.pop().expect("non-empty idle sessions");
                let slice_end = (next_dispatch + SLICE_BYTES - 1).min(end_inclusive);
                in_flight.push(Box::pin(run_sns_slice(
                    session,
                    next_dispatch,
                    slice_end,
                    clock,
                )));
                next_dispatch = slice_end + 1;
            }

            if !ready.contains_key(&cursor) {
                ensure!(!in_flight.is_empty(), "Moments CDN range made no progress");
                let completed = poll_sns_workers(&mut in_flight).await;
                let mut finished = Vec::with_capacity(completed.len());
                for (done_idx, outcome) in completed.into_iter().rev() {
                    drop(in_flight.swap_remove(done_idx));
                    finished.push(outcome);
                }
                for (session, slice_start, slice_end, outcome) in finished {
                    idle_sessions.push(session);
                    ready.insert(slice_start, (slice_end, outcome));
                }
            }

            while cursor <= end_inclusive {
                let Some((slice_end, outcome)) = ready.remove(&cursor) else {
                    break;
                };
                match outcome? {
                    SnsRangeStep::HttpsRedirect(_) => {
                        return Err(RangeUnsupported::new(
                            "Moments CDN redirected unexpectedly mid-range",
                        )
                        .into());
                    }
                    SnsRangeStep::Bytes {
                        total,
                        bytes,
                        encryption: enc,
                    } => {
                        ensure!(
                            total == probe.total_bytes,
                            "Moments CDN representation changed during transfer"
                        );
                        if enc != SnsEncryption::None {
                            return Err(RangeUnsupported::new(format!(
                                "Moments CDN returned encrypted bytes at offset {cursor}"
                            ))
                            .into());
                        }
                        ensure!(!bytes.is_empty(), "Moments CDN range made no progress");
                        let expected_len = slice_end - cursor + 1;
                        sink.write_all(&bytes).await?;
                        emitted += bytes.len() as u64;
                        cursor += bytes.len() as u64;
                        if (bytes.len() as u64) < expected_len && cursor <= end_inclusive {
                            // Server returned a shorter slice than requested: drop prefetches
                            // ahead of `cursor` and continue sequentially.
                            in_flight.clear();
                            ready.clear();
                            concurrency = 1;
                            if idle_sessions.is_empty() {
                                idle_sessions.push(SnsRangeSession::new(
                                    streams,
                                    route,
                                    cdn_url.clone(),
                                    Some(&probe.carrier),
                                )?);
                            }
                            next_dispatch = cursor;
                            break;
                        }
                    }
                }
            }
        }
        sink.flush().await?;
        Ok(emitted)
    }
    .await;

    drop(in_flight);
    for mut session in idle_sessions {
        session.close().await;
    }
    result
}

/// Stream one inclusive plaintext byte range `[start, end_inclusive]` of a
/// regular Moments video previously probed by [`probe_sns_video_range_cdn`].
#[allow(clippy::too_many_arguments)]
pub async fn stream_sns_video_range_cdn(
    routes: &SnsCdnRoutes,
    source: &SnsMediaSource,
    probe: &SnsVideoRangeProbe,
    start: u64,
    end_inclusive: u64,
    streams: &dyn StreamTransport,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    sink: &mut (impl AsyncDownloadSink + ?Sized),
) -> Result<u64> {
    ensure!(
        probe.total_bytes > 0 && start <= end_inclusive && end_inclusive < probe.total_bytes,
        "Invalid Moments video byte range"
    );
    if matches!(&probe.carrier, SnsPinnedCarrier::Https { .. }) {
        return stream_sns_video_range_https(source, probe, start, end_inclusive, http, sink).await;
    }

    let mut cursor = start;
    let mut emitted = 0u64;
    if cursor < probe.prefix_plain.len() as u64 {
        let take_end = end_inclusive.min(probe.prefix_plain.len() as u64 - 1);
        let slice = &probe.prefix_plain[cursor as usize..=take_end as usize];
        sink.write_all(slice).await?;
        emitted += slice.len() as u64;
        cursor = take_end + 1;
    }
    if cursor > end_inclusive {
        sink.flush().await?;
        return Ok(emitted);
    }

    let route = routes
        .download(SnsDownloadTarget::Video)
        .context("No Moments CDN download route")?;
    let streamed = stream_sns_cdn_pipelined(
        route,
        source.cdn_url()?,
        probe,
        cursor,
        end_inclusive,
        streams,
        clock,
        sink,
    )
    .await
    .map_err(map_sns_cdn_error)?;
    Ok(emitted + streamed)
}
