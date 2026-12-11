//! Downloading a Moments video, or a video post's thumbnail, through the
//! Moments CDN, as the official Linux 4.1.13.26 client does when the address
//! names one of its approved video hosts ([`SNS_APPROVED_VIDEO_HOSTS`]) and
//! `getcdndns` has a download route (business type 3, operation 2): Mars
//! `0xAB` stream frames with command 10005 to the route's addresses, never to
//! the address's own host. The frame's fields carry the feed address
//! unchanged, with `idx` and `token` added as for any download.
//!
//! The file comes in 256 KiB ranges, one request at a time on one
//! connection; the first range also gives the file's size. A reply may move
//! the download to other CDN addresses (`redirect_proto` PRIVATE), which keep
//! command 10005, or to an HTTP address (`redirectcdnurl`). The official
//! client follows such an address over plain HTTP if it is `http://`; here
//! only an `https://` one with a verified certificate is followed. An
//! `http://` one is refused, counted in `redirectfail`, and the download goes
//! on with command 10005, as the official client goes back to it when a
//! redirect fails.
//!
//! Deliberately unlike the official client, everything goes over TLS on 443
//! with SNI `wxapp.tc.qq.com` and a verified certificate: no QUIC, no plain
//! TCP when the route offers no TLS (the caller then downloads from the
//! address's own host over HTTPS, see [`SnsDownloadCarrier`]), and no
//! plain-HTTP redirect.
use super::link::{read_more, Link};
use super::route::SnsCdnRoute;
use super::wire::{frame_header_for, put_field, FRAME_HEADER_BYTES};
use super::*;
use crate::moments::{SnsEncryption, SnsMediaKind, SnsMediaReply, SnsMediaSource};
use crate::transport::{
    AsyncByteStream, CertificateNameMismatch, Clock, HttpTransport, StreamTransport,
};

/// The official client's approved video hosts (`clicfg_approved_videohosts`,
/// the list it sets at startup), in its order. A host is compared exactly,
/// case included, as the official client compares it.
pub const SNS_APPROVED_VIDEO_HOSTS: [&str; 36] = [
    "weixinf.tc.qq.com",
    "szwbwxsns.video.qq.com",
    "szxzwxsns.video.qq.com",
    "szzjwxsns.video.qq.com",
    "shwbwxsns.video.qq.com",
    "shxzwxsns.video.qq.com",
    "shzjwxsns.video.qq.com",
    "wxsnsdy.wxs.qq.com",
    "vweixinthumb.tc.qq.com",
    "wxsnsdythumb.wxs.qq.com",
    "wxappthumb.tc.qq.com",
    "wxapp.tc.qq.com",
    "wxsnsdysvp.wxs.qq.com",
    "finder.video.qq.com",
    "findermp.video.qq.com",
    "weixinf.tc.qq.com.cn",
    "szwbwxsns.video.qq.com.cn",
    "szxzwxsns.video.qq.com.cn",
    "szzjwxsns.video.qq.com.cn",
    "shwbwxsns.video.qq.com.cn",
    "shxzwxsns.video.qq.com.cn",
    "shzjwxsns.video.qq.com.cn",
    "wxsnsdy.wxs.qq.com.cn",
    "vweixinthumb.tc.qq.com.cn",
    "wxsnsdythumb.wxs.qq.com.cn",
    "wxappthumb.tc.qq.com.cn",
    "wxapp.tc.qq.com.cn",
    "wxsnsdysvp.wxs.qq.com.cn",
    "finder.video.qq.com.cn",
    "findermp.video.qq.com.cn",
    "snsvideo.c2c.qq.com.cn",
    "wxsnsdy.video.qq.com.cn",
    "snsvideo.hk.wechat.com",
    "snsvideo.c2c.wechat.com",
    "findera4.video.qq.com",
    "vweixinf.tc.qq.com",
];

/// Command of a Moments video download frame.
pub(super) const SNS_DOWNLOAD_CMD: u16 = 10005;
/// Operation of a download, as routing rules name it.
pub(super) const DOWNLOAD_OP: u32 = 2;
/// App type of a video post's thumbnail download.
const SNS_VIDEO_THUMB_APP_TYPE: u32 = 150;
/// File type of a video post's thumbnail download.
const SNS_VIDEO_THUMB_FILE_TYPE: u32 = 20205;
/// Bytes asked for in one range: the official client's default slice.
pub(super) const SLICE_BYTES: u64 = 256 * 1024;
/// A range at or after this offset still asks for a CDN redirect.
pub(super) const REDIRECT_ASK_FROM: u64 = 0x20000;
/// Largest reply frame: one slice and its fields.
const MAX_FRAME_BYTES: usize = SLICE_BYTES as usize + 64 * 1024;
/// Times one range is sent again after a retryable refusal or a lost
/// connection.
pub(super) const MAX_RETRIES_PER_RANGE: u32 = 2;
/// Longest wait a reply's `retrysec` may ask for.
pub(super) const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
/// Redirects followed or refused in one download.
pub(super) const MAX_REDIRECTS: u32 = 3;
/// Each read or write may wait this long.
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(60);
/// The route is no longer valid: read `getcdndns` again.
const ROUTE_INVALID: i64 = -5_103_011;
/// Codes that move the download elsewhere.
const REDIRECT_CODES: [i64; 2] = [-5_103_302, -5_103_303];
/// Codes the official client sends a range again for when the reply has no
/// `isretry`.
const RETRYABLE: [i64; 12] = [
    -5_103_100, -5_103_179, -5_103_202, -5_103_205, -5_103_211, -5_103_215, -5_103_216, -5_103_217,
    -5_103_302, -5_103_303, -12_009, -5_202_163,
];

/// Which file of a post a Moments CDN download is for.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsDownloadTarget {
    /// A post's video (app type 102, file type 20202).
    Video,
    /// A video post's thumbnail (app type 150, file type 20205).
    VideoThumb,
}

impl SnsDownloadTarget {
    pub(super) fn app(self) -> u32 {
        match self {
            Self::Video => SNS_VIDEO_APP_TYPE,
            Self::VideoThumb => SNS_VIDEO_THUMB_APP_TYPE,
        }
    }
    pub(super) fn file_type(self) -> u32 {
        match self {
            Self::Video => SNS_VIDEO_FILE_TYPE,
            Self::VideoThumb => SNS_VIDEO_THUMB_FILE_TYPE,
        }
    }
    fn kind(self) -> SnsMediaKind {
        match self {
            Self::Video => SnsMediaKind::Video,
            Self::VideoThumb => SnsMediaKind::Image,
        }
    }
    fn max_bytes(self) -> u64 {
        match self {
            Self::Video => crate::moments::MAX_SNS_VIDEO_BYTES as u64,
            Self::VideoThumb => crate::moments::MAX_SNS_IMAGE_BYTES as u64,
        }
    }
}

/// How a Moments file is fetched, from where the official client would fetch
/// it: see [`sns_download_carrier`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsDownloadCarrier {
    /// Through the Moments CDN with command 10005 over TLS, as the official
    /// client does: [`download_sns_video_cdn`].
    Cdn,
    /// The official client would use the Moments CDN, but the route offers
    /// no TLS and it would send plain TCP. This crate downloads from the
    /// address's own host over HTTPS instead.
    CdnWithoutTls,
    /// From the address's own host, over HTTPS: the address is not on an
    /// approved video host, or `getcdndns` has no download route.
    Host,
}

/// Whether the official client would fetch `source` through the Moments CDN:
/// its address names an approved video host (compared exactly, case
/// included) and `routes` has a download route for `target`.
pub fn sns_download_carrier(
    routes: &SnsCdnRoutes,
    source: &SnsMediaSource,
    target: SnsDownloadTarget,
) -> SnsDownloadCarrier {
    let Some(route) = routes.download(target) else {
        return SnsDownloadCarrier::Host;
    };
    if !raw_host(&source.url).is_some_and(|host| SNS_APPROVED_VIDEO_HOSTS.contains(&host)) {
        return SnsDownloadCarrier::Host;
    }
    if route.tls {
        SnsDownloadCarrier::Cdn
    } else {
        SnsDownloadCarrier::CdnWithoutTls
    }
}

/// An address's host exactly as written, as the official client's URL parser
/// keeps it (the `url` crate would lower its case).
fn raw_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#', ':']).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|host| !host.is_empty())
}

/// The route stopped being valid (`retcode` -5103011, or `isgetcdn`): read
/// `getcdndns` again and download once more.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnsRouteStale;

impl std::fmt::Display for SnsRouteStale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Moments CDN route no longer valid")
    }
}

impl std::error::Error for SnsRouteStale {}

/// What a Moments CDN download did besides fetching the file, for the
/// caller's log. Holds hosts only, never an address's path or query.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnsCdnDownloadNotes {
    /// Ranges sent again after a retryable refusal or a lost connection.
    pub retries: u32,
    /// Moves to other CDN addresses (`redirect_proto` PRIVATE) followed.
    pub private_redirects: u32,
    /// The host of the `https://` redirect address the file came from.
    pub https_redirect: Option<String>,
    /// Hosts of `http://` redirect addresses refused.
    pub refused_redirects: Vec<String>,
    /// `https://` redirect addresses that failed, by host, with why (a
    /// certificate not valid for the host names it): the download went on
    /// with command 10005, as the official client goes back to it.
    pub failed_redirects: Vec<(String, String)>,
}

/// Download `source` through the Moments CDN with command 10005, over TLS:
/// see the module comment. `source` must use [`SnsDownloadCarrier::Cdn`]
/// with `routes`. The reply is the file as sent, with its encrypted prefix
/// (`X-encflag`/`X-enclen`) still to be removed by
/// [`SnsMediaReply::into_plain`]. A refusal is a
/// [`ServiceRejected`](crate::ServiceRejected) error under
/// `moments_media_download_failed`; a route no longer valid is
/// [`SnsRouteStale`]. `http` fetches an `https://` redirect address and must
/// verify certificates and not follow redirects itself.
pub async fn download_sns_video_cdn(
    routes: &SnsCdnRoutes,
    source: &SnsMediaSource,
    target: SnsDownloadTarget,
    streams: &dyn StreamTransport,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
) -> Result<(SnsMediaReply, SnsCdnDownloadNotes)> {
    ensure!(
        sns_download_carrier(routes, source, target) == SnsDownloadCarrier::Cdn,
        "No Moments CDN download route over TLS for this address"
    );
    let route = routes
        .download(target)
        .context("No Moments CDN download route")?;
    let (_, key) = source.request()?;
    let mut download = Download {
        link: Link::download(streams, route, IO_TIMEOUT),
        route,
        target,
        url: source.cdn_url()?,
        task: u64::from_le_bytes(crate::crypto::random::<8>()?),
        ips: route.config.server_ips.clone(),
        route_ips: true,
        stream: None,
        flag: None,
        ticket: None,
        video_format: None,
        last_retcode: 0,
        attempt: 1,
        last_ip: None,
        redirect_fail: 0,
        redirects: 0,
        redirect_url_seen: false,
        notes: SnsCdnDownloadNotes::default(),
    };
    let result = download.file(source, key, clock, http).await;
    download.close().await;
    let reply = result.map_err(|error| {
        if error.downcast_ref::<SnsRouteStale>().is_some() {
            return error;
        }
        // As on the HTTPS path: a certificate not valid for its name is its
        // own failure, naming the host and the certificate's names.
        if let Some(mismatch) = error.downcast_ref::<CertificateNameMismatch>() {
            return anyhow::Error::new(mismatch.clone())
                .context("moments_media_certificate_mismatch");
        }
        error.context("moments_media_download_failed")
    })?;
    Ok((reply, download.notes))
}

/// One range's reply: its bytes and the file's size, or the whole file from
/// an `https://` redirect address.
enum Range {
    Bytes {
        total: u64,
        start: u64,
        bytes: Vec<u8>,
        encryption: SnsEncryption,
    },
    Redirected(SnsMediaReply),
}

/// What a reply asks for, in the official client's order of checks.
pub(super) enum Verdict {
    Success,
    RedirectUrl(String),
    PrivateRedirect(Vec<Ipv4Addr>),
    RouteStale,
    Retry(Duration),
    Refused,
}

struct Download<'a> {
    link: Link<'a>,
    route: &'a SnsCdnRoute,
    target: SnsDownloadTarget,
    /// The feed address with `idx` and `token`, scheme unchanged.
    url: String,
    task: u64,
    /// Addresses to connect to: the route's, or a PRIVATE redirect's.
    ips: Vec<Ipv4Addr>,
    /// Whether `ips` are the route's, whose slots `ipseq` names.
    route_ips: bool,
    /// The open connection and the index of its address in `ips`.
    stream: Option<(Box<dyn AsyncByteStream>, usize)>,
    /// The server's `X-snsvideoflag`, replayed.
    flag: Option<Vec<u8>>,
    /// The server's `X-snsvideoticket`, replayed.
    ticket: Option<Vec<u8>>,
    /// The server's `videoformat`, sent back as `lastvideoformat`.
    video_format: Option<Vec<u8>>,
    last_retcode: i64,
    /// Connection attempt for the current request, from 1.
    attempt: u32,
    /// The address of the previous failed attempt.
    last_ip: Option<Ipv4Addr>,
    redirect_fail: u32,
    /// Redirects followed or refused.
    redirects: u32,
    /// A redirect address arrived, followed or not.
    redirect_url_seen: bool,
    notes: SnsCdnDownloadNotes,
}

impl Download<'_> {
    async fn file(
        &mut self,
        source: &SnsMediaSource,
        key: u64,
        clock: &dyn Clock,
        http: &dyn HttpTransport,
    ) -> Result<SnsMediaReply> {
        let mut data = Vec::new();
        let mut total = None;
        let mut encryption = SnsEncryption::None;
        loop {
            let start = data.len() as u64;
            let end = match total {
                None => start + SLICE_BYTES - 1,
                Some(total) => (start + SLICE_BYTES).min(total) - 1,
            };
            match self.range((start, end), source, key, clock, http).await? {
                Range::Redirected(reply) => return Ok(reply),
                Range::Bytes {
                    total: size,
                    start: from,
                    bytes,
                    encryption: found,
                } => {
                    ensure!(
                        total.is_none_or(|t| t == size) && from == start,
                        "Moments CDN reply for another range or file size"
                    );
                    total = Some(size);
                    if encryption == SnsEncryption::None {
                        encryption = found;
                    }
                    data.extend_from_slice(&bytes);
                }
            }
            if total.is_some_and(|t| data.len() as u64 >= t) {
                break;
            }
        }
        Ok(SnsMediaReply::new(
            data,
            encryption,
            key,
            self.target.kind(),
            source.md5.clone(),
        ))
    }

    /// Fetch one range, sending it again, following redirects or waiting as
    /// the replies ask.
    async fn range(
        &mut self,
        span: (u64, u64),
        source: &SnsMediaSource,
        key: u64,
        clock: &dyn Clock,
        http: &dyn HttpTransport,
    ) -> Result<Range> {
        let (start, end) = span;
        let mut retries = 0;
        self.attempt = 1;
        loop {
            let reply = match self.exchange(start, end).await {
                Ok(reply) => reply,
                // A lost connection: connect again and send the range again.
                Err(_) if retries < MAX_RETRIES_PER_RANGE => {
                    retries += 1;
                    self.notes.retries += 1;
                    self.drop_connection();
                    continue;
                }
                Err(error) => return Err(error),
            };
            let (fields, data) = reply;
            self.remember(&fields)?;
            match verdict(&fields)? {
                Verdict::Success => return self.success(&fields, data, start, end),
                Verdict::RedirectUrl(url) => {
                    self.count_redirect()?;
                    self.redirect_url_seen = true;
                    if let Some(reply) = self.follow(&url, source, key, http).await? {
                        return Ok(Range::Redirected(reply));
                    }
                    self.redirect_fail += 1;
                }
                Verdict::PrivateRedirect(ips) => {
                    self.count_redirect()?;
                    self.notes.private_redirects += 1;
                    self.close().await;
                    self.ips = ips;
                    self.route_ips = false;
                }
                Verdict::RouteStale => return Err(anyhow::Error::new(SnsRouteStale)),
                Verdict::Retry(wait) if retries < MAX_RETRIES_PER_RANGE => {
                    retries += 1;
                    self.notes.retries += 1;
                    self.drop_connection();
                    clock.sleep(wait.min(MAX_RETRY_WAIT)).await;
                }
                Verdict::Retry(_) | Verdict::Refused => {
                    let code = i32::try_from(self.last_retcode).unwrap_or(i32::MIN);
                    return Err(
                        crate::ServiceRejected::new(crate::Service::CdnDownload, code).into(),
                    );
                }
            }
        }
    }

    fn count_redirect(&mut self) -> Result<()> {
        self.redirects += 1;
        ensure!(
            self.redirects <= MAX_REDIRECTS,
            "Too many Moments CDN redirects"
        );
        Ok(())
    }

    /// Fetch the whole file from a redirect address if it is `https://` and
    /// its host is a WeChat media host; `None` after refusing it.
    async fn follow(
        &mut self,
        url: &str,
        original: &SnsMediaSource,
        key: u64,
        http: &dyn HttpTransport,
    ) -> Result<Option<SnsMediaReply>> {
        let host = raw_host(url).unwrap_or_default().to_owned();
        if !url.starts_with("https://") {
            self.notes.refused_redirects.push(host);
            return Ok(None);
        }
        let source = SnsMediaSource {
            kind: self.target.kind(),
            url: url.to_owned(),
            key: 0,
            enc_idx: 0,
            token: String::new(),
            // The post's key decrypts the file wherever it comes from.
            enc_key: (key != 0).then_some(key),
            md5: original.md5.clone(),
        };
        // A video's thumbnail keeps its encrypted prefix read, as the
        // official video downloader reads it.
        let fetched = match self.target {
            SnsDownloadTarget::VideoThumb => {
                crate::moments::download_sns_video_thumb_async(&source, http).await
            }
            SnsDownloadTarget::Video => {
                crate::moments::download_sns_media_async(&source, http).await
            }
        };
        match fetched {
            Ok(reply) => {
                self.notes.https_redirect = Some(host);
                Ok(Some(reply))
            }
            // As the official client, a failed redirect goes back to
            // command 10005; why it failed is kept for the log.
            Err(error) => {
                self.notes
                    .failed_redirects
                    .push((host, format!("{error:#}")));
                Ok(None)
            }
        }
    }

    fn success(
        &mut self,
        fields: &CdnFields,
        data: Vec<u8>,
        start: u64,
        end: u64,
    ) -> Result<Range> {
        let total = u64::try_from(integer(fields, "totalsize")?)?;
        let from = u64::try_from(integer(fields, "rangestart")?)?;
        let to = u64::try_from(integer(fields, "rangeend")?)?;
        ensure!(
            total > 0 && total <= self.target.max_bytes(),
            "Moments CDN file size {total} out of bounds"
        );
        ensure!(
            from == start && to >= from && to <= end.max(from) && to < total,
            "Moments CDN reply range {from}-{to} for {start}-{end}"
        );
        ensure!(
            data.len() as u64 == to - from + 1,
            "Moments CDN reply carries {} bytes for {from}-{to}",
            data.len()
        );
        Ok(Range::Bytes {
            total,
            start: from,
            bytes: data,
            encryption: encryption(fields),
        })
    }

    /// Keep what the server asks to be sent back.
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

    /// Send one range request and read its reply frame: the fields and the
    /// media bytes after `filedata`.
    async fn exchange(&mut self, start: u64, end: u64) -> Result<(CdnFields, Vec<u8>)> {
        if self.stream.is_none() {
            let (stream, index) = self.link.open(&self.ips).await?;
            self.stream = Some((stream, index));
        }
        let index = self.stream.as_ref().map_or(0, |(_, index)| *index);
        let sequence = next_sequence();
        let frame = self.request(start, end, sequence, index)?;
        let ip = self.ips[index];
        let (stream, _) = self
            .stream
            .as_mut()
            .context("Moments CDN connection closed")?;
        exchange_on(&mut **stream, &frame, sequence)
            .await
            .with_context(|| format!("Moments video download from {ip}:443 ({})", self.route))
    }

    /// A range request in the official field order (see the module comment
    /// of the tests for the table it follows).
    fn request(&self, start: u64, end: u64, sequence: u32, index: usize) -> Result<Vec<u8>> {
        let c = &self.route.config;
        let (province, city, isp) = self.route.location();
        let mut body = Vec::new();
        let mut put = |key: &str, value: &[u8]| put_field(&mut body, key, value);
        put("ver", text(c.version).as_slice());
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
        if self.target == SnsDownloadTarget::Video {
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
            if !self.redirect_url_seen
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
        }
        let body_len = u32::try_from(body.len())?;
        let mut frame =
            frame_header_for(SNS_DOWNLOAD_CMD, body_len, u32::try_from(c.uin)?)?.to_vec();
        frame.extend_from_slice(&body);
        Ok(frame)
    }

    /// Forget a connection that failed or that a reply asks to leave; the
    /// next request opens another and reports this attempt (`retrycnt`,
    /// `lastip`), as the official client does.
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

pub(super) fn text(value: impl ToString) -> Vec<u8> {
    value.to_string().into_bytes()
}

/// The encrypted prefix a reply names (`X-encflag` and `X-enclen`): the only
/// encryption a command 10005 download reads.
pub(super) fn encryption(fields: &CdnFields) -> SnsEncryption {
    let number = |key: &str| integer(fields, key).unwrap_or(0);
    let length = number("x-enclen");
    if number("x-encflag") != 0 && length > 0 {
        SnsEncryption::Prefix(usize::try_from(length).unwrap_or(usize::MAX))
    } else {
        SnsEncryption::None
    }
}

/// What a reply asks for: a redirect address first (with any code), then
/// a PRIVATE redirect, a stale route, success, or a retry the reply's
/// `isretry` or the official list allows; anything else is a refusal.
pub(super) fn verdict(fields: &CdnFields) -> Result<Verdict> {
    let retcode = integer(fields, "retcode")?;
    let flag = |key: &str| integer(fields, key).unwrap_or(0) != 0;
    let redirect_url = ["redirectcdnurl", "fileurl"]
        .iter()
        .find_map(|key| fields.get(*key).filter(|v| !v.is_empty()));
    if let Some(url) = redirect_url {
        return Ok(Verdict::RedirectUrl(String::from_utf8(url.clone())?));
    }
    if REDIRECT_CODES.contains(&retcode)
        && fields.get("redirect_proto").map(Vec::as_slice) == Some(b"PRIVATE")
    {
        let ips: Vec<Ipv4Addr> = ["redirect_ip1", "redirect_ip2"]
            .iter()
            .filter_map(|key| fields.get(*key))
            .filter_map(|raw| std::str::from_utf8(raw).ok()?.parse().ok())
            .filter(|ip| public_ipv4(*ip))
            .collect();
        if !ips.is_empty() {
            return Ok(Verdict::PrivateRedirect(ips));
        }
    }
    if retcode == ROUTE_INVALID || flag("isgetcdn") {
        return Ok(Verdict::RouteStale);
    }
    if retcode == 0 && !flag("isoverload") {
        return Ok(Verdict::Success);
    }
    let retry = match fields.get("isretry") {
        Some(_) => flag("isretry"),
        None => RETRYABLE.contains(&retcode) || retcode == 0,
    };
    if retry {
        let seconds = integer(fields, "retrysec").unwrap_or(0).clamp(0, 10) as u64;
        return Ok(Verdict::Retry(Duration::from_secs(seconds)));
    }
    Ok(Verdict::Refused)
}

/// Write `frame` and read one reply frame for `sequence`.
pub(super) async fn exchange_on(
    stream: &mut dyn AsyncByteStream,
    frame: &[u8],
    sequence: u32,
) -> Result<(CdnFields, Vec<u8>)> {
    stream.write_all(frame, IO_TIMEOUT).await?;
    let mut buffer = Vec::new();
    loop {
        let parsed = download_reply_frame(&buffer).with_context(|| reply_note(&buffer))?;
        if let Some((used, fields, data)) = parsed {
            ensure!(used == buffer.len(), "Moments CDN sent more than one reply");
            ensure!(
                u64::try_from(integer(&fields, "seq")?)? == u64::from(sequence),
                "Moments CDN reply for another request"
            );
            return Ok((fields, data));
        }
        let more = read_more(stream, &mut buffer, IO_TIMEOUT, MAX_FRAME_BYTES)
            .await
            .with_context(|| reply_note(&buffer))?;
        ensure!(
            more,
            "Moments CDN closed the connection before its reply, {}",
            reply_note(&buffer)
        );
    }
}

/// How much of a reply arrived and how it starts: the first 32 bytes in hex,
/// and as text when they read as text (an HTTP status line, say). Bytes the
/// server sent, for the daemon log.
fn reply_note(buffer: &[u8]) -> String {
    let first = &buffer[..buffer.len().min(32)];
    let text = if !first.is_empty()
        && first
            .iter()
            .all(|b| b.is_ascii_graphic() || b" \r\n\t".contains(b))
    {
        format!(
            " (text \"{}\")",
            String::from_utf8_lossy(first).escape_debug()
        )
    } else {
        String::new()
    };
    format!(
        "{} reply bytes read, first {}: {}{text}",
        buffer.len(),
        first.len(),
        hex::encode(first)
    )
}

/// One command 10005 reply frame from the front of `buffer`: the bytes it
/// takes, its fields and the media bytes of a `filedata` field, which must be
/// the last one.
pub(super) fn download_reply_frame(buffer: &[u8]) -> Result<Option<(usize, CdnFields, Vec<u8>)>> {
    if buffer.len() < FRAME_HEADER_BYTES {
        return Ok(None);
    }
    ensure!(buffer[0] == 0xab, "Moments CDN reply is no 0xAB frame");
    let total = u32::from_be_bytes(buffer[1..5].try_into()?) as usize;
    // The official reader keeps the command without comparing it.
    let command = u16::from_be_bytes(buffer[5..7].try_into()?);
    let body_len = u32::from_be_bytes(buffer[21..25].try_into()?) as usize;
    ensure!(
        (FRAME_HEADER_BYTES..=MAX_FRAME_BYTES).contains(&total)
            && body_len == total - FRAME_HEADER_BYTES,
        "Invalid Moments CDN reply frame header (command {command}, total {total}, body {body_len})"
    );
    if buffer.len() < total {
        return Ok(None);
    }
    let body = &buffer[FRAME_HEADER_BYTES..total];
    let mut cursor = crate::mmtls::Cursor::new(body);
    let mut fields = CdnFields::new();
    let mut data = Vec::new();
    let mut consumed = 0;
    while consumed < body.len() {
        ensure!(fields.len() < 256, "Too many Moments CDN reply fields");
        let key = cursor.sized(4)?;
        let value = cursor.sized(4)?;
        consumed += 8 + key.len() + value.len();
        ensure!(
            !key.is_empty()
                && key.len() <= 128
                && key
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "Invalid Moments CDN reply key"
        );
        let key = std::str::from_utf8(key)?.to_ascii_lowercase();
        if key == "filedata" {
            ensure!(
                consumed == body.len(),
                "Moments CDN filedata is not the last field"
            );
            data = value.to_vec();
            break;
        }
        ensure!(
            fields.insert(key, value.to_vec()).is_none(),
            "Duplicate Moments CDN reply key"
        );
    }
    Ok(Some((total, fields, data)))
}
