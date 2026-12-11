//! Uploading a Moments photo or video to the Moments CDN as the official
//! Linux 4.1.13.26 client does: business type 3, the plain file (business
//! type 3 is never AES-encrypted, so the declared and raw sizes are the
//! same), no recipient, app type 101 and file type 20201 for a photo, 102 and
//! 20202 for a video. The route is chosen as the official client chooses it,
//! see [`decode_sns_cdn_routes`].
//!
//! - A photo is one request in a binary stream frame (command 10002), with
//!   its fields in the official packers' order and the file's bytes last; see
//!   `sns_wire.rs`. The client does not use HTTP for it.
//! - A video always takes the three-step multiphase upload over HTTP/1.1:
//!   `POST /sns/apply` with its cover inline, one `POST /sns/uploadblock` per
//!   1 MiB block and `POST /sns/fin` with the blocks' etags.
//!
//! Both go only over TLS, as the official client sends them when the route
//! offers it; unlike that client, nothing falls back to plain TCP. See
//! `sns_link.rs`. The file's bytes carry no AES layer of WeChat's own: the
//! official client leaves business type 3 out of it.
//!
//! Every request is sent once, as the official client sends it once at this
//! level: a connection that fails before any byte is written moves on to the
//! next address, and anything after that leaves the outcome unknown.
//!
//! Each photo request carries `rsaver` 1 and `rsavalue`, a fresh 16-byte key
//! encrypted with the client's built-in RSA key, as the official client sends
//! them even though business type 3 encrypts nothing. `safeproto` is 0, so
//! the normal routing table applies.
use super::*;
use anyhow::Context;
use std::sync::atomic::{AtomicU32, Ordering};

#[path = "sns_download.rs"]
mod download;
#[path = "sns_link.rs"]
mod link;
#[path = "sns_range.rs"]
mod range;
#[cfg(test)]
#[path = "sns_range_tests.rs"]
mod range_tests;
#[path = "sns_route.rs"]
mod route;
#[path = "sns_wire.rs"]
mod wire;
use download::DOWNLOAD_OP;
pub use download::{
    download_sns_video_cdn, sns_download_carrier, SnsCdnDownloadNotes, SnsDownloadCarrier,
    SnsDownloadTarget, SnsRouteStale, SNS_APPROVED_VIDEO_HOSTS,
};
pub use range::{
    probe_sns_video_range_cdn, probe_sns_video_range_https, stream_sns_video_range_cdn,
    stream_sns_video_range_https, SnsVideoRangeProbe,
};
pub use route::{decode_sns_cdn_routes, SnsCdnRoutes};
use route::{SnsCdnRoute, SNS_BIZ, UPLOAD_OP};
use wire::Fields;

/// App type of a Moments photo upload.
pub const SNS_PHOTO_APP_TYPE: u32 = 101;
/// App type of a Moments video upload.
pub const SNS_VIDEO_APP_TYPE: u32 = 102;
/// File type of a Moments photo upload.
pub const SNS_PHOTO_FILE_TYPE: u32 = 20201;
/// File type of a Moments video upload.
pub const SNS_VIDEO_FILE_TYPE: u32 = 20202;
/// Largest photo uploaded: the official client's limit for a long image.
pub const MAX_SNS_PHOTO_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
/// Largest video uploaded.
pub const MAX_SNS_VIDEO_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Largest video cover uploaded.
pub const MAX_SNS_COVER_BYTES: usize = 2 * 1024 * 1024;
/// Block size of a video upload, as the official multiphase uploader uses.
pub const SNS_VIDEO_BLOCK_BYTES: usize = 1024 * 1024;
const MAX_SNS_URL_BYTES: usize = 4096;
const MAX_UPINFO_BYTES: usize = 65536;
const MAX_ETAG_BYTES: usize = 8192;
/// `from` of a multiphase request: the official default when the caller
/// names no source.
const UPLOAD_FROM: u32 = 8;
/// The modulus (big-endian hex) of the client's built-in 1024-bit RSA key
/// for `rsavalue`; the exponent is 65537. `rsaver` names it as version 1.
const RSA_MODULUS_HEX: &str = concat!(
    "BFEDFFB5EA28509F9C89ED83FA7FDDA8881435D444E984D53A98AD8E9410F114",
    "5EDD537890E10456190B22E6E5006455EFC6C12E41FDA985F38FBBC7213ECB81",
    "0E3053D4B8D74FFBC70B4600ABD728202322AFCE1406046631261BD5EE3D4472",
    "1082FEAB74340D73645DC0D02A293B962B9D47E4A64100BD7524DE00D9D3B5C1",
);
const RSA_EXPONENT: u32 = 65537;

/// The official client's request sequence: one counter for all uploads,
/// starting at 1 and skipping 0 when it wraps.
static SEQUENCE: AtomicU32 = AtomicU32::new(1);

fn next_sequence() -> u32 {
    loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        if sequence != 0 {
            return sequence;
        }
    }
}

/// Why a Moments upload was refused before anything was sent. Uploads go
/// only over TLS, deliberately unlike the official client, which keeps plain
/// TCP as a last resort.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsCarrierUnsupported {
    /// The stream transport opens no TLS connections
    /// ([`crate::transport::StreamTransport::connect_tls`]).
    Tls,
    /// The route offers no TLS, and an upload is never sent in the clear.
    RouteWithoutTls,
}

impl std::fmt::Display for SnsCarrierUnsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Tls => "Moments upload needs TLS, which this transport doesn't open",
            Self::RouteWithoutTls => {
                "Moments upload route offers no TLS, and uploads are never sent unencrypted"
            }
        })
    }
}

impl std::error::Error for SnsCarrierUnsupported {}

/// Whether an upload is a photo or a video.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsUploadKind {
    /// A photo: one stream request.
    Photo,
    /// A video with its cover: a multiphase upload.
    Video,
}

/// One prepared Moments photo or video to upload, as plain bytes.
#[derive(Clone)]
pub struct SnsUpload {
    /// Photo or video.
    pub kind: SnsUploadKind,
    /// The prepared JPEG or MP4.
    pub data: Vec<u8>,
    /// The upload's file key: for a photo `publish_<unix ms>_<index>` (see
    /// [`sns_photo_file_key`]), for a video the upload's own ID.
    pub file_key: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// A video's cover JPEG; none for a photo, whose thumbnail the server
    /// makes.
    pub cover: Option<Vec<u8>>,
}

impl std::fmt::Debug for SnsUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnsUpload")
            .field("kind", &self.kind)
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// What an accepted upload returned: the addresses the post XML names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnsUploaded {
    /// The file's address (`fileurl`).
    pub url: String,
    /// The thumbnail's address (`thumburl`).
    pub thumb_url: String,
    /// Lowercase hex MD5 of the uploaded file.
    pub md5: String,
    /// Size in bytes of the uploaded file.
    pub total_size: u64,
}

/// A photo's file key as the official client builds it: `publish_`, the Unix
/// time in milliseconds, `_` and the photo's position in the post.
pub fn sns_photo_file_key(unix_ms: u64, index: usize) -> String {
    format!("publish_{unix_ms}_{index}")
}

fn check_upload(upload: &SnsUpload) -> Result<()> {
    let limit = match upload.kind {
        SnsUploadKind::Photo => MAX_SNS_PHOTO_UPLOAD_BYTES,
        SnsUploadKind::Video => MAX_SNS_VIDEO_UPLOAD_BYTES,
    };
    ensure!(
        !upload.data.is_empty() && upload.data.len() <= limit,
        "Moments upload size outside limit"
    );
    ensure!(
        !upload.file_key.is_empty()
            && upload.file_key.len() <= 128
            && upload
                .file_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "Invalid Moments upload file key"
    );
    ensure!(
        (1..=32_768).contains(&upload.width) && (1..=32_768).contains(&upload.height),
        "Moments upload dimensions outside limit"
    );
    match (upload.kind, &upload.cover) {
        (SnsUploadKind::Photo, None) => {}
        (SnsUploadKind::Video, Some(cover)) => ensure!(
            !cover.is_empty() && cover.len() <= MAX_SNS_COVER_BYTES,
            "Moments video cover size outside limit"
        ),
        _ => bail!("A Moments video needs a cover and a photo has none"),
    }
    Ok(())
}

fn text(value: impl ToString) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn fields(pairs: Vec<(&str, Vec<u8>)>) -> Fields {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// A photo request's fields in the official packers' order (before
/// `filedata`, which goes last).
fn photo_fields(
    route: &SnsCdnRoute,
    sequence: u32,
    task: u64,
    rsa_value: Vec<u8>,
    upload: &SnsUpload,
    md5: &str,
) -> Fields {
    let c = &route.config;
    let (province, city, isp) = route.location();
    let total = upload.data.len();
    fields(vec![
        ("ver", text(c.version)),
        ("weixinnum", text(c.uin)),
        ("province", text(province)),
        ("city", text(city)),
        ("isp", text(isp)),
        ("seq", text(sequence)),
        ("clientversion", text(c.client_version)),
        ("clientostype", c.client_os_type.clone().into_bytes()),
        ("authkey", c.auth_key.clone()),
        ("nettype", text(1)),
        ("acceptdupack", text(1)),
        ("rsaver", text(1)),
        ("rsavalue", rsa_value),
        ("filetype", text(SNS_PHOTO_FILE_TYPE)),
        ("wxchattype", text(0)),
        ("taskid", text(task)),
        ("totalsize", text(total)),
        ("rawtotalsize", text(total)),
        ("lastretcode", text(0)),
        ("cli-quic-flag", text(0)),
        ("hasthumb", text(0)),
        ("touser", vec![]),
        ("compresstype", text(0)),
        ("enablehit", text(0)),
        ("existancecheck", text(0)),
        ("apptype", text(SNS_PHOTO_APP_TYPE)),
        ("filekey", upload.file_key.clone().into_bytes()),
        ("offset", text(0)),
        ("thumbtotalsize", text(0)),
        ("rawthumbsize", text(0)),
        ("rawthumbmd5", vec![]),
        ("thumbcrc", text(0)),
        ("largesvideo", text(0)),
        ("sourceflag", text(0)),
        ("advideoflag", text(0)),
        ("filemd5", md5.as_bytes().to_vec()),
        ("rawfilemd5", md5.as_bytes().to_vec()),
        ("filecrc", text(adler32_zero(&upload.data))),
        ("file_format", text(0)),
        ("mid_format", text(0)),
        ("setofpicformat", vec![]),
    ])
}

/// The fields every multiphase request starts with, in the official schema's
/// order. The first attempt has no previous IP, so `lastip` is empty and
/// left out with the other empty fields.
fn multiphase_common(
    route: &SnsCdnRoute,
    sequence: u32,
    task: u64,
    file_key: &str,
    ip_index: usize,
) -> Vec<(&'static str, Vec<u8>)> {
    let c = &route.config;
    let (province, city, isp) = route.location();
    vec![
        ("ver", text(c.version)),
        ("seq", text(sequence)),
        ("weixinnum", text(c.uin)),
        ("authkey", c.auth_key.clone()),
        ("nettype", text(1)),
        ("clientversion", text(c.client_version)),
        ("clientostype", c.client_os_type.clone().into_bytes()),
        ("taskid", text(task)),
        ("filekey", file_key.as_bytes().to_vec()),
        ("from", text(UPLOAD_FROM)),
        ("bizid", text(route.rule.biz)),
        ("appid", text(route.rule.app)),
        ("filetype", text(SNS_VIDEO_FILE_TYPE)),
        ("optype", text(route.rule.op)),
        ("expectbizid", text(SNS_BIZ)),
        ("expectappid", text(SNS_VIDEO_APP_TYPE)),
        ("expectfiletype", text(SNS_VIDEO_FILE_TYPE)),
        ("expectoptype", text(UPLOAD_OP)),
        ("frontid", text(c.front_id)),
        ("waitsec", text(0)),
        ("retrycnt", text(0)),
        ("lastretcode", text(0)),
        ("ipseq", text(ip_index)),
        ("cli-quic-flag", text(0)),
        ("province", text(province)),
        ("city", text(city)),
        ("isp", text(isp)),
    ]
}

/// The step-specific fields after the common ones.
enum Step<'a> {
    /// `sns/apply`: sizes, the cover inline, the file's key again and MD5.
    Apply {
        total: usize,
        cover: &'a [u8],
        md5: &'a str,
    },
    /// `sns/uploadblock`: one block at `offset`.
    Block {
        upinfo: &'a [u8],
        offset: usize,
        block: &'a [u8],
    },
    /// `sns/fin`: the blocks' etags in order.
    Fin {
        upinfo: &'a [u8],
        etags: &'a [Vec<u8>],
    },
}

impl Step<'_> {
    fn path(&self) -> &'static str {
        match self {
            Self::Apply { .. } => "/sns/apply",
            Self::Block { .. } => "/sns/uploadblock",
            Self::Fin { .. } => "/sns/fin",
        }
    }
}

/// A multiphase request's fields, empty ones included (the body leaves them
/// out). `filekey` repeats in `apply` and `weixinnum` in `uploadblock`, as
/// the official schemas list them twice.
fn multiphase_fields(
    route: &SnsCdnRoute,
    sequence: u32,
    task: u64,
    file_key: &str,
    ip_index: usize,
    step: &Step<'_>,
) -> Fields {
    let mut pairs = multiphase_common(route, sequence, task, file_key, ip_index);
    let app = text(SNS_VIDEO_APP_TYPE);
    match step {
        Step::Apply { total, cover, md5 } => pairs.extend([
            ("apptype", app),
            ("blocksize", text(SNS_VIDEO_BLOCK_BYTES)),
            ("rawsize", text(total)),
            ("rawthumbsize", text(cover.len())),
            ("hasthumb", text(1)),
            ("thumbdata", cover.to_vec()),
            ("filekey", file_key.as_bytes().to_vec()),
            ("filemd5", md5.as_bytes().to_vec()),
        ]),
        Step::Block {
            upinfo,
            offset,
            block,
        } => pairs.extend([
            ("upinfo", upinfo.to_vec()),
            (
                "blockmd5",
                hex::encode(crate::crypto::md5(block)).into_bytes(),
            ),
            ("apptype", app),
            ("weixinnum", text(route.config.uin)),
            ("type", text(SNS_VIDEO_FILE_TYPE)),
            ("rangestart", text(offset)),
            ("blockdata", block.to_vec()),
        ]),
        Step::Fin { upinfo, .. } => {
            pairs.extend([("upinfo", upinfo.to_vec()), ("apptype", app)]);
        }
    }
    let mut out = fields(pairs);
    if let Step::Fin { etags, .. } = step {
        for (index, etag) in etags.iter().enumerate() {
            out.push((format!("etag_{index}"), etag.clone()));
        }
    }
    out
}

/// An address the CDN returned: HTTP or HTTPS on a WeChat media host.
fn returned_url(reply: &CdnFields, key: &str) -> Result<String> {
    let raw = reply
        .get(key)
        .with_context(|| format!("Moments upload reply without {key}"))?;
    let value = std::str::from_utf8(raw)?;
    ensure!(
        value.len() <= MAX_SNS_URL_BYTES,
        "Moments upload address too long"
    );
    crate::moments::media_url(value, crate::moments::SnsMediaKind::Video)?;
    Ok(value.to_owned())
}

/// A non-empty reply value of at most `limit` bytes.
fn returned_value(reply: &CdnFields, key: &str, limit: usize) -> Result<Vec<u8>> {
    reply
        .get(key)
        .filter(|v| !v.is_empty() && v.len() <= limit)
        .cloned()
        .with_context(|| format!("Moments upload reply without {key}"))
}

/// Upload one Moments photo or video on `routes`, over `streams`, waiting at
/// most `timeout` for each read or write. Each request is sent once. A
/// refusal is a [`ServiceRejected`] error of the CDN upload service, or a
/// [`crate::CdnHttpStatus`] for a video step; a failure before any byte was
/// written carries [`crate::NativeRequestNotSubmitted`]; any other failure
/// leaves the outcome unknown.
pub async fn upload_sns(
    routes: &SnsCdnRoutes,
    upload: &SnsUpload,
    streams: &dyn crate::transport::StreamTransport,
    timeout: Duration,
) -> Result<SnsUploaded> {
    check_upload(upload).map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
    let route = routes.route(upload.kind);
    let md5 = hex::encode(crate::crypto::md5(&upload.data));
    let task = u64::from_le_bytes(crate::crypto::random::<8>()?);
    let mut link = link::Link::new(streams, route, timeout);
    match upload.kind {
        SnsUploadKind::Photo => upload_photo(&mut link, route, upload, task, md5).await,
        SnsUploadKind::Video => upload_video(&mut link, route, upload, task, md5).await,
    }
}

async fn upload_photo(
    link: &mut link::Link<'_>,
    route: &SnsCdnRoute,
    upload: &SnsUpload,
    task: u64,
    md5: String,
) -> Result<SnsUploaded> {
    let modulus = hex::decode(RSA_MODULUS_HEX)?;
    let rsa_value = crate::crypto::rsa_pkcs1v15_encrypt(
        &modulus,
        RSA_EXPONENT,
        &crate::crypto::random::<16>()?,
    )?;
    let sequence = next_sequence();
    let fields = photo_fields(route, sequence, task, rsa_value, upload, &md5);
    let total = u32::try_from(upload.data.len())?;
    let head = wire::photo_frame_head(&fields, total, route.config.uin as u32)?;
    let reply = link.photo(&head, &upload.data, sequence).await?;
    if reply.contains_key("recvlen") {
        ensure!(
            u64::try_from(integer(&reply, "recvlen")?)? == u64::from(total),
            "Moments upload incomplete"
        );
    }
    Ok(SnsUploaded {
        url: returned_url(&reply, "fileurl")?,
        thumb_url: returned_url(&reply, "thumburl")?,
        md5,
        total_size: u64::from(total),
    })
}

async fn upload_video(
    link: &mut link::Link<'_>,
    route: &SnsCdnRoute,
    upload: &SnsUpload,
    task: u64,
    md5: String,
) -> Result<SnsUploaded> {
    let cover = upload
        .cover
        .as_deref()
        .context("Moments video cover missing")?;
    let key = upload.file_key.as_str();
    let apply = Step::Apply {
        total: upload.data.len(),
        cover,
        md5: &md5,
    };
    let apply = send_step(link, route, task, key, apply).await?;
    let thumb_url = returned_url(&apply, "thumburl")?;
    let upinfo = returned_value(&apply, "upinfo", MAX_UPINFO_BYTES)?;
    let mut etags = Vec::new();
    for (index, block) in upload.data.chunks(SNS_VIDEO_BLOCK_BYTES).enumerate() {
        let step = Step::Block {
            upinfo: &upinfo,
            offset: index * SNS_VIDEO_BLOCK_BYTES,
            block,
        };
        let reply = send_step(link, route, task, key, step).await?;
        etags.push(returned_value(&reply, "etag", MAX_ETAG_BYTES)?);
    }
    let step = Step::Fin {
        upinfo: &upinfo,
        etags: &etags,
    };
    let fin = send_step(link, route, task, key, step).await?;
    Ok(SnsUploaded {
        url: returned_url(&fin, "fileurl")?,
        thumb_url,
        md5,
        total_size: upload.data.len() as u64,
    })
}

/// Send one multiphase step with a new sequence.
async fn send_step(
    link: &mut link::Link<'_>,
    route: &SnsCdnRoute,
    task: u64,
    key: &str,
    step: Step<'_>,
) -> Result<CdnFields> {
    let sequence = next_sequence();
    link.step(step.path(), sequence, |ip| {
        wire::multiphase_body(&multiphase_fields(route, sequence, task, key, ip, &step))
    })
    .await
}

#[cfg(test)]
#[path = "sns_upload_tests.rs"]
mod tests;
