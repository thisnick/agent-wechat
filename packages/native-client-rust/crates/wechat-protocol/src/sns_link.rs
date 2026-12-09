//! Sending a Moments upload's requests over the account's stream transport.
//! Each request goes on a new connection to the route's first address that
//! accepts one. A failed connection sends nothing, so the next address is
//! tried; once any byte of a request was written, the request is never sent
//! again, and a failure leaves its outcome unknown.
//!
//! - A photo goes over TLS to port 443 of each IP in order, with the official
//!   SNI, when the route offers TLS, as the official client sends it. A route
//!   without TLS would take plain TCP with a connect-time check (command
//!   10004) this crate doesn't send, or QUIC, which it doesn't speak: such a
//!   photo fails before anything is sent ([`SnsCarrierUnsupported`]).
//! - A video's steps go over plain TCP to each IP's ports in order (443 then
//!   80 by default).
use super::route::SnsCdnRoute;
use super::wire::{http_request, http_response, reply_fields, reply_frame, MAX_REPLY_BYTES};
use super::*;
use crate::transport::{AsyncByteStream, ReadOutcome, StreamTransport, TransportError};

/// The name the official client presents (SNI) when it uploads a Moments
/// photo over TLS.
const TLS_SERVER_NAME: &str = "sni.wxapp.tc.qq.com";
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
            sent: false,
        }
    }

    /// A connection to the route's first address that accepts one, the
    /// index of its IP in the route and its port.
    async fn connect(&self) -> Result<(Box<dyn AsyncByteStream>, usize, u16)> {
        let mut last = None;
        let timeout = CONNECT_TIMEOUT.min(self.timeout);
        for (index, ip) in self.route.config.server_ips.iter().enumerate() {
            for port in &self.route.ports {
                match self.streams.connect(&ip.to_string(), *port, timeout).await {
                    Ok(stream) => return Ok((stream, index, *port)),
                    Err(error) => last = Some(error),
                }
            }
        }
        let error = last
            .unwrap_or_else(|| anyhow::anyhow!("Moments CDN route has no address"))
            .context(format!(
                "No Moments CDN address accepted a connection ({})",
                self.route
            ));
        // Nothing of this upload reached WeChat.
        Err(if self.sent {
            error
        } else {
            error.context(crate::NativeRequestNotSubmitted)
        })
    }

    /// A TLS connection to port 443 of the route's first IP that accepts
    /// one, and the index of its IP. A transport that opens no TLS stops at
    /// once: no other address would differ.
    async fn connect_tls(&self) -> Result<(Box<dyn AsyncByteStream>, usize, u16)> {
        let mut last = None;
        let timeout = CONNECT_TIMEOUT.min(self.timeout);
        for (index, ip) in self.route.config.server_ips.iter().enumerate() {
            let opened = self
                .streams
                .connect_tls(&ip.to_string(), TLS_PORT, TLS_SERVER_NAME, timeout)
                .await;
            match opened {
                Ok(stream) => return Ok((stream, index, TLS_PORT)),
                Err(error) if tls_unsupported(&error) => {
                    return Err(error
                        .context(SnsCarrierUnsupported::Tls)
                        .context(crate::NativeRequestNotSubmitted));
                }
                Err(error) => last = Some(error),
            }
        }
        let error = last
            .unwrap_or_else(|| anyhow::anyhow!("Moments CDN route has no address"))
            .context(format!(
                "No Moments CDN address accepted a TLS connection ({})",
                self.route
            ));
        Err(if self.sent {
            error
        } else {
            error.context(crate::NativeRequestNotSubmitted)
        })
    }

    /// Send a photo's frame (`head`, then the file in 256 KiB pieces) and
    /// read reply frames until one carries the file's address or a refusal.
    pub(super) async fn photo(
        &mut self,
        head: &[u8],
        data: &[u8],
        sequence: u32,
    ) -> Result<CdnFields> {
        if !self.route.tls {
            return Err(anyhow::Error::new(SnsCarrierUnsupported::PlainTcp)
                .context(format!(
                    "Moments photo route offers no TLS ({})",
                    self.route
                ))
                .context(crate::NativeRequestNotSubmitted));
        }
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
        let (mut stream, index, port) = self.connect().await?;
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
        let more = read_more(stream, &mut buffer, timeout)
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
        let closed = !read_more(stream, &mut buffer, timeout).await?;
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

/// Read more of a reply into `buffer`; false when the peer closed.
async fn read_more(
    stream: &mut dyn AsyncByteStream,
    buffer: &mut Vec<u8>,
    timeout: Duration,
) -> Result<bool> {
    ensure!(
        buffer.len() <= 2 * MAX_REPLY_BYTES,
        "Moments upload reply too large"
    );
    let mut piece = [0u8; READ_BYTES];
    match stream.read(&mut piece, timeout).await? {
        ReadOutcome::Bytes(read) => {
            buffer.extend(&piece[..read]);
            Ok(true)
        }
        ReadOutcome::Eof => Ok(false),
        ReadOutcome::TimedOut => {
            Err(anyhow::Error::new(TransportError::Timeout)
                .context("Moments upload reply timed out"))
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
