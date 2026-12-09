//! Sending a Moments upload's requests over the account's stream transport,
//! only ever over TLS: a photo's frame and each of a video's HTTP steps go on
//! a new TLS connection to port 443 of the route's first IP that accepts one,
//! with the official SNI, as the official client sends both upload tasks. The
//! bytes inside are what the official client sends (a step's `Host` is still
//! the CDN address).
//!
//! A failed connection or handshake sends nothing, so the next IP is tried,
//! again over TLS; once any byte of a request was written, the request is
//! never sent again, and a failure leaves its outcome unknown.
//!
//! Deliberately unlike the official client, nothing is ever sent in the
//! clear. That client tries QUIC, then TLS, and keeps plain TCP as a last
//! resort ("deprecated proto"); here a route that offers no TLS, or a host
//! whose transport opens no TLS, refuses the upload before anything is sent
//! ([`SnsCarrierUnsupported`]).
use super::route::SnsCdnRoute;
use super::wire::{http_request, http_response, reply_fields, reply_frame, MAX_REPLY_BYTES};
use super::*;
use crate::transport::{AsyncByteStream, ReadOutcome, StreamTransport, TransportError};

/// The name the official client presents (SNI) when it uploads Moments media
/// over TLS.
const TLS_SERVER_NAME: &str = "sni.wxapp.tc.qq.com";
/// The name it presents when it downloads a Moments video over TLS
/// (`clicfg_cdn_c2c_sni_hostname`).
const DOWNLOAD_SERVER_NAME: &str = "wxapp.tc.qq.com";
/// TLS goes to port 443, whatever TCP ports the route lists.
const TLS_PORT: u16 = 443;
/// Longest a connection may take, within the request's own timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Pieces a photo's bytes are written in, as the official client streams them.
const WRITE_CHUNK_BYTES: usize = 256 * 1024;
/// Most reply frames read for one photo (progress frames, then the result).
const MAX_REPLY_FRAMES: usize = 64;
const READ_BYTES: usize = 16 * 1024;
/// Reply bytes kept to show in an error when a reply is cut short or
/// unreadable. A reply carries no account data before its fields.
const SHOWN_REPLY_BYTES: usize = 64;

pub(super) struct Link<'a> {
    streams: &'a dyn StreamTransport,
    route: &'a SnsCdnRoute,
    timeout: Duration,
    server_name: &'static str,
    /// Whether any byte of this upload was written to a connection.
    sent: bool,
}

impl<'a> Link<'a> {
    pub(super) fn new(
        streams: &'a dyn StreamTransport,
        route: &'a SnsCdnRoute,
        timeout: Duration,
    ) -> Self {
        Self {
            streams,
            route,
            timeout,
            server_name: TLS_SERVER_NAME,
            sent: false,
        }
    }

    /// A link for a video download: the download SNI.
    pub(super) fn download(
        streams: &'a dyn StreamTransport,
        route: &'a SnsCdnRoute,
        timeout: Duration,
    ) -> Self {
        Self {
            server_name: DOWNLOAD_SERVER_NAME,
            ..Self::new(streams, route, timeout)
        }
    }

    /// A TLS connection to port 443 of the route's first IP that accepts
    /// one, and the index of its IP: the only connection an upload uses. A
    /// route without TLS, or a transport that opens no TLS, refuses the
    /// upload at once, before anything is sent.
    async fn connect_tls(&self) -> Result<(Box<dyn AsyncByteStream>, usize, u16)> {
        if !self.route.tls {
            return Err(anyhow::Error::new(SnsCarrierUnsupported::RouteWithoutTls)
                .context(format!(
                    "Moments upload route offers no TLS ({})",
                    self.route
                ))
                .context(crate::NativeRequestNotSubmitted));
        }
        let (stream, index) = self
            .open(&self.route.config.server_ips)
            .await
            .map_err(|error| {
                if self.sent || error.downcast_ref::<SnsCarrierUnsupported>().is_some() {
                    error
                } else {
                    error.context(crate::NativeRequestNotSubmitted)
                }
            })?;
        Ok((stream, index, TLS_PORT))
    }

    /// A TLS connection to port 443 of the first of `ips` that accepts one,
    /// with this link's server name, and the index of its address. A
    /// transport that opens no TLS fails at once with
    /// [`SnsCarrierUnsupported::Tls`].
    pub(super) async fn open(&self, ips: &[Ipv4Addr]) -> Result<(Box<dyn AsyncByteStream>, usize)> {
        let mut last = None;
        let timeout = CONNECT_TIMEOUT.min(self.timeout);
        for (index, ip) in ips.iter().enumerate() {
            let opened = self
                .streams
                .connect_tls(&ip.to_string(), TLS_PORT, self.server_name, timeout)
                .await;
            match opened {
                Ok(stream) => return Ok((stream, index)),
                Err(error) if tls_unsupported(&error) => {
                    return Err(error
                        .context(SnsCarrierUnsupported::Tls)
                        .context(crate::NativeRequestNotSubmitted));
                }
                Err(error) => last = Some(error),
            }
        }
        Err(last
            .unwrap_or_else(|| anyhow::anyhow!("Moments CDN route has no address"))
            .context(format!(
                "No Moments CDN address accepted a TLS connection ({})",
                self.route
            )))
    }

    /// Send a photo's frame (`head`, then the file in 256 KiB pieces) and
    /// read reply frames until one carries the file's address or a refusal.
    pub(super) async fn photo(
        &mut self,
        head: &[u8],
        data: &[u8],
        sequence: u32,
    ) -> Result<CdnFields> {
        let (mut stream, index, port) = self.connect_tls().await?;
        self.sent = true;
        let result = photo_on(&mut *stream, head, data, sequence, self.timeout).await;
        let _ = stream.close().await;
        let ip = self.route.config.server_ips[index];
        result.with_context(|| format!("Moments photo upload to {ip}:{port} ({})", self.route))
    }

    /// Send one multiphase step to `path`. `body(ip index)` builds its body
    /// once connected, since the body names the IP used.
    pub(super) async fn step(
        &mut self,
        path: &str,
        sequence: u32,
        body: impl FnOnce(usize) -> Vec<u8>,
    ) -> Result<CdnFields> {
        let (mut stream, index, port) = self.connect_tls().await?;
        let ip = self.route.config.server_ips[index];
        let request = http_request(path, ip, sequence, &body(index));
        self.sent = true;
        let result = step_on(&mut *stream, &request, self.timeout).await;
        let _ = stream.close().await;
        let fields = result
            .with_context(|| format!("Moments upload {path} to {ip}:{port} ({})", self.route))?;
        check_reply(&fields, sequence)?;
        Ok(fields)
    }
}

async fn photo_on(
    stream: &mut dyn AsyncByteStream,
    head: &[u8],
    data: &[u8],
    sequence: u32,
    timeout: Duration,
) -> Result<CdnFields> {
    let total = head.len() + data.len();
    let mut written = 0;
    for piece in std::iter::once(head).chain(data.chunks(WRITE_CHUNK_BYTES)) {
        stream
            .write_all(piece, timeout)
            .await
            .with_context(|| format!("while sending, {written} of {total} bytes written"))?;
        written += piece.len();
    }
    let mut buffer = Vec::new();
    let mut received = 0;
    // The first reply bytes, shown when the reply is cut short or unreadable.
    let mut first = Vec::new();
    let mut frames = 0;
    loop {
        while let Some((used, fields)) =
            reply_frame(&buffer).with_context(|| reply_note(received, &first))?
        {
            buffer.drain(..used);
            frames += 1;
            ensure!(
                frames <= MAX_REPLY_FRAMES,
                "Too many Moments upload reply frames"
            );
            check_reply(&fields, sequence)?;
            if fields.get("fileurl").is_some_and(|url| !url.is_empty()) {
                return Ok(fields);
            }
        }
        let before = buffer.len();
        let more = read_more(stream, &mut buffer, timeout, MAX_REPLY_BYTES)
            .await
            .with_context(|| reply_note(received, &first))?;
        ensure!(
            more,
            "Moments upload connection closed before its reply, {}",
            reply_note(received, &first)
        );
        let new = &buffer[before..];
        let room = SHOWN_REPLY_BYTES.saturating_sub(first.len());
        first.extend(&new[..new.len().min(room)]);
        received += new.len();
    }
}

/// How much of a reply arrived, with its first bytes in hex.
fn reply_note(received: usize, first: &[u8]) -> String {
    format!(
        "after sending, {received} reply bytes received (first {}: {})",
        first.len(),
        hex::encode(first)
    )
}

async fn step_on(
    stream: &mut dyn AsyncByteStream,
    request: &[u8],
    timeout: Duration,
) -> Result<CdnFields> {
    stream.write_all(request, timeout).await?;
    let mut buffer = Vec::new();
    loop {
        let closed = !read_more(stream, &mut buffer, timeout, MAX_REPLY_BYTES).await?;
        if let Some((status, body)) = http_response(&buffer, closed)? {
            if status != 200 {
                return Err(anyhow::Error::new(crate::CdnHttpStatus { status }));
            }
            return reply_fields(&body);
        }
    }
}

/// Whether the transport refused to open TLS at all.
fn tls_unsupported(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<TransportError>() == Some(&TransportError::TlsUnsupported)
    })
}

/// Read more of a reply into `buffer`, which may hold up to twice `max`
/// bytes; false when the peer closed.
pub(super) async fn read_more(
    stream: &mut dyn AsyncByteStream,
    buffer: &mut Vec<u8>,
    timeout: Duration,
    max: usize,
) -> Result<bool> {
    ensure!(buffer.len() <= 2 * max, "Moments CDN reply too large");
    let mut piece = [0u8; READ_BYTES];
    match stream.read(&mut piece, timeout).await? {
        ReadOutcome::Bytes(read) => {
            buffer.extend(&piece[..read]);
            Ok(true)
        }
        ReadOutcome::Eof => Ok(false),
        ReadOutcome::TimedOut => {
            Err(anyhow::Error::new(TransportError::Timeout).context("Moments CDN reply timed out"))
        }
    }
}

/// A reply the official client accepts: `ver`, `seq` and `retcode` present,
/// `seq` that of the request and `retcode` 0. Any other code is a refusal of
/// this request; a reply for another request is no answer to it.
pub(super) fn check_reply(reply: &CdnFields, sequence: u32) -> Result<()> {
    ensure!(
        ["ver", "seq", "retcode"]
            .iter()
            .all(|key| reply.contains_key(*key)),
        "Moments upload reply incomplete"
    );
    ensure!(
        u64::try_from(integer(reply, "seq")?)? == u64::from(sequence),
        "Moments upload correlation mismatch"
    );
    ServiceRejected::check_wide(Service::CdnUpload, integer(reply, "retcode")?)?;
    Ok(())
}
