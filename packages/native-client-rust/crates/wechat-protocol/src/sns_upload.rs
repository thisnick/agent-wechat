//! Uploading a Moments photo or video to the Moments CDN, as the official
//! Linux 4.1.13.26 client prepares the upload: business type 3, the plain file
//! (business type 3 is never AES-encrypted, so the declared and raw sizes are
//! the same), no recipient, app type 101 and file type 20201 for a photo, 102
//! and 20202 for a video. The route is the Moments CDN group of `getcdndns`
//! (field 3, `SnsDnsInfo`), see [`decode_sns_cdn_config`].
//!
//! A photo is one single-phase `snsuploadbig` request; a video always takes the
//! three-step multiphase upload (`apply` with its cover inline, 1 MiB
//! `uploadblock`s, `fin`). The official client's uploader packs the same key and
//! value fields as its chat uploads; this module sends them on the same HTTP
//! carrier as this crate's chat uploads. Which fields each request carries
//! follows the official packers where the field names are known and this
//! crate's chat carrier otherwise. Every request is sent once: the session
//! makes no retry, as the official client makes none at this level, and an
//! upload whose reply is lost has an unknown outcome.
//!
//! Not sent: `mp4identify`, which the official client adds for a video. Its
//! digest is not implemented here.
use super::*;
use anyhow::Context;

/// App type of a Moments photo upload.
pub const SNS_PHOTO_APP_TYPE: u32 = 101;
/// App type of a Moments video upload.
pub const SNS_VIDEO_APP_TYPE: u32 = 102;
/// File type of a Moments photo upload.
pub const SNS_PHOTO_FILE_TYPE: u32 = 20201;
/// File type of a Moments video upload.
pub const SNS_VIDEO_FILE_TYPE: u32 = 20202;
/// Path of the single-phase photo upload (`snsuploadbig`).
pub const SNS_PHOTO_UPLOAD_PATH: &str = "/snsuploadbig";
/// Largest photo uploaded: the official client's limit for a long image.
pub const MAX_SNS_PHOTO_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
/// Largest video uploaded.
pub const MAX_SNS_VIDEO_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Largest video cover uploaded.
pub const MAX_SNS_COVER_BYTES: usize = 2 * 1024 * 1024;
/// Block size of a video upload, as the official multiphase uploader uses.
pub const SNS_VIDEO_BLOCK_BYTES: usize = 1024 * 1024;
/// The single-phase request carries the whole photo.
pub(super) const MAX_SNS_REQUEST_BODY: usize = MAX_SNS_PHOTO_UPLOAD_BYTES + 64 * 1024;
const MAX_SNS_URL_BYTES: usize = 4096;
const MAX_UPINFO_BYTES: usize = 65536;
/// `thumbfiletype` of a JPEG cover, as this crate's chat carrier sends it.
const COVER_FILE_TYPE: u64 = 3;
/// `largesvideo` of a Moments video, as the official uploader sets it.
const LARGE_VIDEO: u64 = 30;

/// Decode the Moments CDN group (`SnsDnsInfo`, field 3) of an authenticated
/// `getcdndns` reply. It has the layout of the chat group (field 2) that
/// [`decode_cdn_config`] reads.
pub fn decode_sns_cdn_config(input: &[u8], account: &AccountState) -> Result<CdnConfig> {
    decode_cdn_group(input, account, 3)
}

/// The paths of a video's multiphase upload: `/sns/<uin>/<seq>/<file type>/<step>`,
/// the layout of this crate's chat multiphase paths with the `sns` prefix the
/// official uploader's step names carry.
pub(super) fn sns_multiphase_path(path: &str, uin: u64, sequence: u32) -> bool {
    let parts: Vec<_> = path.split('/').collect();
    parts.len() == 6
        && parts[0].is_empty()
        && parts[1] == "sns"
        && parts[2] == uin.to_string()
        && sequence > 0
        && parts[3] == sequence.to_string()
        && parts[4] == SNS_VIDEO_FILE_TYPE.to_string()
        && matches!(parts[5], "apply" | "uploadblock" | "fin")
}

/// Whether an upload is a photo or a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnsUploadKind {
    /// A photo: one single-phase request.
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
    /// The file's address (`fileurl`, `file_url` for a video).
    pub url: String,
    /// The thumbnail's address (`thumburl`, `thumb_url` for a video).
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

/// The fields every Moments upload request starts with.
fn base_fields(conf: &CdnConfig, sequence: u32, upload: &SnsUpload, md5: &str) -> CdnFields {
    let (file_type, app_type, safe) = match upload.kind {
        SnsUploadKind::Photo => (SNS_PHOTO_FILE_TYPE, SNS_PHOTO_APP_TYPE, 1),
        // The multiphase uploader always turns the safe protocol off.
        SnsUploadKind::Video => (SNS_VIDEO_FILE_TYPE, SNS_VIDEO_APP_TYPE, 0),
    };
    let total = upload.data.len() as u64;
    let mut f = shared(conf, sequence, file_type);
    for (k, v) in [
        ("safeproto", safe),
        ("apptype", u64::from(app_type)),
        ("compresstype", 0),
        // The single-phase photo task turns the hit check off.
        ("enablehit", 0),
        ("existancecheck", 0),
        ("totalsize", total),
        ("rawtotalsize", total),
        ("filecrc", u64::from(adler32_zero(&upload.data))),
    ] {
        put(&mut f, k, v);
    }
    f.insert("filekey".into(), upload.file_key.as_bytes().to_vec());
    f.insert("filemd5".into(), md5.as_bytes().to_vec());
    f.insert("rawfilemd5".into(), md5.as_bytes().to_vec());
    f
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

fn check_reply(reply: &CdnFields, sequence: u32) -> Result<()> {
    let code = integer(reply, "retcode")?;
    ServiceRejected::check_wide(Service::CdnUpload, code)?;
    if reply.contains_key("seq") {
        ensure!(
            u64::try_from(integer(reply, "seq")?)? == u64::from(sequence),
            "Moments upload correlation mismatch"
        );
    }
    Ok(())
}

impl CdnClient {
    /// Upload one Moments photo or video, sending each request once. A
    /// rejection is a [`ServiceRejected`] error of the CDN upload service; a
    /// transport failure after a request was handed over leaves the outcome
    /// unknown.
    pub async fn upload_sns_async(
        &self,
        upload: &SnsUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<SnsUploaded> {
        check_upload(upload)?;
        let md5 = hex::encode(md5(&upload.data));
        let mut session = self.async_session_once(http, clock);
        match upload.kind {
            SnsUploadKind::Photo => self.upload_sns_photo(&mut session, upload, md5).await,
            SnsUploadKind::Video => self.upload_sns_video(&mut session, upload, md5).await,
        }
    }

    async fn upload_sns_photo(
        &self,
        session: &mut AsyncCdnSession<'_>,
        upload: &SnsUpload,
        md5: String,
    ) -> Result<SnsUploaded> {
        let total = upload.data.len() as u64;
        let mut f = base_fields(&self.config, 1, upload, &md5);
        for (k, v) in [
            ("hasthumb", 0),
            ("imgwidth", u64::from(upload.width)),
            ("imgheight", u64::from(upload.height)),
            ("rangestart", 0),
            ("rangeend", total - 1),
        ] {
            put(&mut f, k, v);
        }
        f.insert("touser".into(), vec![]);
        f.insert("filedata".into(), upload.data.clone());
        let reply = session.post(SNS_PHOTO_UPLOAD_PATH, &f, || Ok(())).await?;
        check_reply(&reply, 1)?;
        if reply.contains_key("recvlen") {
            ensure!(
                u64::try_from(integer(&reply, "recvlen")?)? == total,
                "Moments upload incomplete"
            );
        }
        Ok(SnsUploaded {
            url: returned_url(&reply, "fileurl")?,
            thumb_url: returned_url(&reply, "thumburl")?,
            md5,
            total_size: total,
        })
    }

    async fn upload_sns_video(
        &self,
        session: &mut AsyncCdnSession<'_>,
        upload: &SnsUpload,
        md5: String,
    ) -> Result<SnsUploaded> {
        let uin = self.config.uin;
        let path = |sequence: u32, step: &str| {
            format!("/sns/{uin}/{sequence}/{SNS_VIDEO_FILE_TYPE}/{step}")
        };
        let cover = upload
            .cover
            .as_deref()
            .context("Moments video cover missing")?;
        let mut sequence = 1;
        let mut apply = base_fields(&self.config, sequence, upload, &md5);
        for (k, v) in [
            ("type", u64::from(SNS_VIDEO_FILE_TYPE)),
            ("largesvideo", LARGE_VIDEO),
            ("hasthumb", 1),
            ("thumbfiletype", COVER_FILE_TYPE),
            ("thumbtotalsize", cover.len() as u64),
            ("rawthumbsize", cover.len() as u64),
            ("thumbcrc", u64::from(adler32_zero(cover))),
        ] {
            put(&mut apply, k, v);
        }
        apply.insert(
            "rawthumbmd5".into(),
            hex::encode(crate::crypto::md5(cover)).into_bytes(),
        );
        apply.insert("thumbdata".into(), cover.to_vec());
        let reply = session
            .post(&path(sequence, "apply"), &apply, || Ok(()))
            .await?;
        check_reply(&reply, sequence)?;
        let thumb_url = returned_url(&reply, "thumb_url")?;
        let upinfo = reply
            .get("upinfo")
            .filter(|v| !v.is_empty() && v.len() <= MAX_UPINFO_BYTES)
            .context("Moments upload reply without upinfo")?
            .clone();
        let mut etags = Vec::new();
        for (index, block) in upload.data.chunks(SNS_VIDEO_BLOCK_BYTES).enumerate() {
            sequence += 1;
            let mut f = base_fields(&self.config, sequence, upload, &md5);
            put(&mut f, "offset", (index * SNS_VIDEO_BLOCK_BYTES) as u64);
            f.insert("upinfo".into(), upinfo.clone());
            f.insert(
                "blockmd5".into(),
                hex::encode(crate::crypto::md5(block)).into_bytes(),
            );
            f.insert("blockdata".into(), block.to_vec());
            let reply = session
                .post(&path(sequence, "uploadblock"), &f, || Ok(()))
                .await?;
            check_reply(&reply, sequence)?;
            let etag = reply
                .get("etag")
                .filter(|v| !v.is_empty() && v.len() <= 8192)
                .context("Moments upload block without etag")?;
            etags.push(etag.clone());
        }
        sequence += 1;
        let mut fin = base_fields(&self.config, sequence, upload, &md5);
        fin.insert("upinfo".into(), upinfo);
        put(&mut fin, "blocksum", etags.len());
        for (index, etag) in etags.into_iter().enumerate() {
            fin.insert(format!("etag_{index}"), etag);
        }
        let reply = session
            .post(&path(sequence, "fin"), &fin, || Ok(()))
            .await?;
        check_reply(&reply, sequence)?;
        Ok(SnsUploaded {
            url: returned_url(&reply, "file_url")?,
            thumb_url,
            md5,
            total_size: upload.data.len() as u64,
        })
    }
}

#[cfg(test)]
#[path = "sns_upload_tests.rs"]
mod tests;
