//! Downloading a post's photos, thumbnails and videos from the Moments CDN.
//!
//! The address, key and decryption follow the official Linux 4.1.13.26
//! client's HTTP path: `idx` and `token` are added to the address only
//! when the media has both an encryption index and a key, the key is the
//! post's `<enc key>` when `<enc>` is 1 and the address's own key otherwise,
//! and the reply's `x-Enc` (whole file) or `X-encflag` with `X-enclen`
//! (a prefix, videos only) headers say which bytes are ISAAC64-encrypted.
//!
//! Every download is requested over HTTPS, with the server's certificate
//! verified by the caller's transport, so nothing is fetched in the clear.
//! For photos this is the official client's own fallback, which rewrites
//! `http://` to `https://` by default. A video, or a video post's thumbnail,
//! on one of the official client's approved video hosts goes through the
//! Moments CDN instead when `getcdndns` has a route offering TLS
//! ([`download_sns_video_cdn`](crate::moments::download_sns_video_cdn)), as
//! the official client sends it; this module fetches everything else. A host
//! whose certificate is not valid for its name fails with
//! `moments_media_certificate_mismatch`.
use crate::transport::{
    CertificateNameMismatch, HttpMethod, HttpRequest, HttpTransport, TransportError,
};
use anyhow::{ensure, Result};
use std::time::Duration;
use wechat_media::isaac64::Isaac64Keystream;

/// Largest photo or thumbnail accepted.
pub const MAX_SNS_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// Largest video accepted.
pub const MAX_SNS_VIDEO_BYTES: usize = 512 * 1024 * 1024;

/// Whether a download is a photo or thumbnail, or a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsMediaKind {
    /// A photo, a thumbnail or a video's cover.
    Image,
    /// A video.
    Video,
}

/// Where one photo, thumbnail or video is, as the post XML gives it: the text
/// and attributes of a `<url>` or `<thumb>` element and the media's `<enc>`.
#[derive(Clone)]
pub struct SnsMediaSource {
    /// Photo or video.
    pub kind: SnsMediaKind,
    /// The element's text, the CDN address.
    pub url: String,
    /// The element's `key` attribute.
    pub key: u64,
    /// The element's `enc_idx` attribute.
    pub enc_idx: i32,
    /// The element's `token` attribute.
    pub token: String,
    /// The `<enc>` element's `key` attribute when its text is 1.
    pub enc_key: Option<u64>,
    /// The element's `md5` attribute when present: the MD5 of the plain file.
    pub md5: Option<String>,
}

impl SnsMediaSource {
    /// The address to request and the decryption key. The key is zero when the
    /// address gives none and `<enc>` is not 1.
    pub fn request(&self) -> Result<(url::Url, u64)> {
        let url = media_url(&self.url, self.kind)?;
        self.with_key(url)
    }

    /// The address a Moments CDN download request carries: as
    /// [`Self::request`] builds it, with `idx` and `token`, but the scheme
    /// left as the post gives it, and unchanged byte for byte when nothing
    /// is added.
    pub(crate) fn cdn_url(&self) -> Result<String> {
        let url = checked_url(&self.url)?;
        if self.enc_idx == 0 || self.key == 0 {
            return Ok(self.url.clone());
        }
        Ok(self.with_key(url)?.0.to_string())
    }

    fn with_key(&self, mut url: url::Url) -> Result<(url::Url, u64)> {
        let mut url_key = 0;
        if self.enc_idx != 0 && self.key != 0 {
            set_query(&mut url, "idx", &self.enc_idx.to_string());
            if !self.token.is_empty() {
                set_query(&mut url, "token", &self.token);
                url_key = self.key;
            }
        }
        let key = match (self.enc_key, self.kind) {
            (Some(key), _) => key,
            (None, SnsMediaKind::Image) => url_key,
            // Videos use the address's key whenever it has one and its index
            // is not negative, with or without a token.
            (None, SnsMediaKind::Video) if self.key != 0 && self.enc_idx >= 0 => self.key,
            (None, SnsMediaKind::Video) => 0,
        };
        Ok((url, key))
    }
}

/// Set one query parameter, replacing any earlier value.
fn set_query(url: &mut url::Url, name: &str, value: &str) {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != name)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    let mut query = url.query_pairs_mut();
    query.extend_pairs(kept);
    query.append_pair(name, value);
}

/// Check a CDN address: HTTP or HTTPS on its default port, a WeChat media host
/// (`*.qpic.cn`, `*.qq.com` or `*.wechat.com`), and no credentials or fragment.
/// The address returned always uses HTTPS: photo addresses are upgraded as the
/// official client does by default, and video addresses too, so `kind` no
/// longer changes the result.
pub fn media_url(value: &str, kind: SnsMediaKind) -> Result<url::Url> {
    let _ = kind;
    let mut url = checked_url(value)?;
    url.set_scheme("https")
        .map_err(|_| anyhow::anyhow!("moments_media_source_invalid"))?;
    Ok(url)
}

/// [`media_url`]'s checks, the scheme left as written.
fn checked_url(value: &str) -> Result<url::Url> {
    ensure!(
        !value.is_empty()
            && value.len() <= 16 * 1024
            && !value.bytes().any(|b| b.is_ascii_control()),
        "moments_media_source_invalid"
    );
    let url =
        url::Url::parse(value).map_err(|_| anyhow::anyhow!("moments_media_source_invalid"))?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let allowed = ["qpic.cn", "qq.com", "wechat.com"]
        .iter()
        .any(|domain| host.ends_with(&format!(".{domain}")));
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && allowed,
        "moments_media_source_not_allowed"
    );
    Ok(url)
}

/// Which bytes of a reply are encrypted, from its headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsEncryption {
    /// The reply is the plain file.
    None,
    /// Every byte is encrypted (`x-Enc` nonzero).
    Whole,
    /// Only the first bytes are (`X-encflag` nonzero and `X-enclen`); videos only.
    Prefix(usize),
}

impl SnsEncryption {
    /// Read the encryption headers of a reply.
    pub fn from_headers(kind: SnsMediaKind, header: impl Fn(&str) -> Option<String>) -> Self {
        Self::read(kind == SnsMediaKind::Video, header)
    }

    /// The headers, with the encrypted prefix read only when `prefix`: the
    /// official client's video downloaders read it, its photo downloader
    /// does not.
    fn read(prefix: bool, header: impl Fn(&str) -> Option<String>) -> Self {
        let number = |name: &str| {
            header(name)
                .and_then(|v| v.trim().parse::<i64>().ok())
                .unwrap_or(0)
        };
        if number("x-Enc") != 0 {
            return Self::Whole;
        }
        let length = number("X-enclen");
        if prefix && number("X-encflag") != 0 && length > 0 {
            return Self::Prefix(usize::try_from(length).unwrap_or(usize::MAX));
        }
        Self::None
    }

    /// What was removed, for a failure's reason.
    fn describe(self) -> String {
        match self {
            Self::None => "not encrypted".into(),
            Self::Whole => "whole file decrypted".into(),
            Self::Prefix(length) => format!("first {length} bytes decrypted"),
        }
    }

    /// Decrypt `data` in place with `key`. Encrypted bytes need a nonzero key.
    pub fn decrypt(self, data: &mut [u8], key: u64) -> Result<()> {
        let covered = match self {
            Self::None => return Ok(()),
            Self::Whole => data.len(),
            Self::Prefix(length) => length.min(data.len()),
        };
        ensure!(key != 0, "moments_media_key_missing");
        Isaac64Keystream::new(key).apply(&mut data[..covered]);
        Ok(())
    }
}

/// A downloaded photo, thumbnail or video as the server sent it. Turn it into
/// the plain file with [`SnsMediaReply::into_plain`].
pub struct SnsMediaReply {
    body: Vec<u8>,
    encryption: SnsEncryption,
    key: u64,
    kind: SnsMediaKind,
    md5: Option<String>,
}

impl SnsMediaReply {
    /// A reply from another download path.
    pub(crate) fn new(
        body: Vec<u8>,
        encryption: SnsEncryption,
        key: u64,
        kind: SnsMediaKind,
        md5: Option<String>,
    ) -> Self {
        Self {
            body,
            encryption,
            key,
            kind,
            md5,
        }
    }

    /// Decrypt what the reply's headers say is encrypted, and check the
    /// advertised MD5 and that the result is an image or an MP4. This is CPU
    /// work over up to [`MAX_SNS_VIDEO_BYTES`]: run it off async workers.
    pub fn into_plain(self) -> Result<Vec<u8>> {
        let Self {
            mut body,
            encryption,
            key,
            kind,
            md5,
        } = self;
        encryption.decrypt(&mut body, key)?;
        check_plain(kind, md5.as_deref(), &body).map_err(|reason| {
            anyhow::anyhow!("{reason}, {}", encryption.describe())
                .context("moments_media_integrity_failed")
        })?;
        Ok(body)
    }
}

/// Download one photo, thumbnail or video, as the server sent it.
///
/// Sends one HTTPS `GET` with the headers the official client's HTTP path
/// always sends (`User-Agent: MicroMessenger Client`) and checks the reply's
/// status, encoding and size. The caller's [`HttpTransport`] must verify the
/// server's certificate, must not follow redirects and is responsible for
/// network boundaries. A certificate that is not valid for the host fails
/// with `moments_media_certificate_mismatch`, which wraps the
/// [`CertificateNameMismatch`] naming the host and the certificate's names.
pub async fn download_sns_media_async(
    source: &SnsMediaSource,
    http: &dyn HttpTransport,
) -> Result<SnsMediaReply> {
    download(source, http, source.kind == SnsMediaKind::Video).await
}

/// [`download_sns_media_async`] for a video post's thumbnail (an image),
/// which the official client fetches with its video downloader: the reply's
/// encrypted prefix (`X-encflag`/`X-enclen`) is read as for a video.
pub async fn download_sns_video_thumb_async(
    source: &SnsMediaSource,
    http: &dyn HttpTransport,
) -> Result<SnsMediaReply> {
    download(source, http, true).await
}

async fn download(
    source: &SnsMediaSource,
    http: &dyn HttpTransport,
    prefix: bool,
) -> Result<SnsMediaReply> {
    let (url, key) = source.request()?;
    let max = match source.kind {
        SnsMediaKind::Image => MAX_SNS_IMAGE_BYTES,
        SnsMediaKind::Video => MAX_SNS_VIDEO_BYTES,
    };
    let response = http
        .send(HttpRequest {
            method: HttpMethod::Get,
            url,
            headers: vec![
                ("Accept".into(), "*/*".into()),
                ("Accept-Encoding".into(), "identity".into()),
                ("User-Agent".into(), "MicroMessenger Client".into()),
            ],
            body: Vec::new(),
            timeout: Duration::from_secs(match source.kind {
                SnsMediaKind::Image => 60,
                SnsMediaKind::Video => 600,
            }),
            max_response_bytes: max,
        })
        .await
        .map_err(|error| {
            if let Some(mismatch) = error.downcast_ref::<CertificateNameMismatch>() {
                return anyhow::Error::new(mismatch.clone())
                    .context("moments_media_certificate_mismatch");
            }
            // The code on top; the transport's reason, which never holds the
            // address, below it for logs.
            let code = match crate::transport::find_transport_error(&error) {
                Some(TransportError::ResponseTooLarge) => "moments_media_too_large",
                Some(TransportError::DestinationNotAllowed) => "moments_media_source_not_allowed",
                _ => "moments_media_download_failed",
            };
            error.context(code)
        })?;
    let failed = |reason: String| anyhow::anyhow!(reason).context("moments_media_download_failed");
    if response.status != 200 {
        // The start of the server's error text, printable characters only.
        let text: String = String::from_utf8_lossy(&response.body)
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(80)
            .collect();
        return Err(failed(format!(
            "HTTP status {}, body \"{text}\"",
            response.status
        )));
    }
    let length = response
        .content_length()
        .map_err(|_| failed("invalid Content-Length".into()))?;
    if !response
        .header_values("content-encoding")
        .into_iter()
        .all(|v| v.trim().eq_ignore_ascii_case("identity"))
    {
        return Err(failed("Content-Encoding is not identity".into()));
    }
    if response.body.is_empty()
        || response.body.len() > max
        || length.is_some_and(|n| n != response.body.len() as u64)
    {
        return Err(failed(format!(
            "{} body bytes, Content-Length {length:?}",
            response.body.len()
        )));
    }
    let encryption = SnsEncryption::read(prefix, |name| response.header(name).map(str::to_owned));
    Ok(SnsMediaReply {
        body: response.body,
        encryption,
        key,
        kind: source.kind,
        md5: source.md5.clone(),
    })
}

/// The plain file must match its advertised MD5 and be an image or an MP4.
/// A failure is what failed: the MD5s, or the size and the first bytes (the
/// file's signature).
fn check_plain(
    kind: SnsMediaKind,
    md5: Option<&str>,
    bytes: &[u8],
) -> std::result::Result<(), String> {
    if let Some(expected) = md5.filter(|v| !v.is_empty()) {
        let actual = hex::encode(crate::crypto::md5(bytes));
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(format!("MD5 {actual}, the post gives {expected}"));
        }
    }
    let start = hex::encode(&bytes[..bytes.len().min(8)]);
    match kind {
        SnsMediaKind::Image if wechat_media::inspect_image(bytes).is_err() => Err(format!(
            "{} bytes, not a known image (starts {start})",
            bytes.len()
        )),
        SnsMediaKind::Video if bytes.len() < 12 || &bytes[4..8] != b"ftyp" => Err(format!(
            "{} bytes, no MP4 ftyp box (starts {start})",
            bytes.len()
        )),
        _ => Ok(()),
    }
}
