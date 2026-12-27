//! Resolving staged uploads and chat messages for Favorites note media blocks
//! outside the account lock: size checks, container/image validation, and
//! thumbnail/duration preparation.
use super::super::*;
use super::{check_note_file_size, FavoriteNoteBlock, PreparedNoteBlock, PreparedNoteMedia};
use crate::downloads::{MSG_TYPE_APP, MSG_TYPE_IMAGE, MSG_TYPE_RECALLED_SYS, MSG_TYPE_VIDEO};
use crate::media::plain::PlainFile;
use crate::{MediaAsset, MediaVariant};
use anyhow::{bail, ensure, Context, Result};
use std::io::{BufReader, Read};
use wechat_error::codes;
use wechat_protocol::favorites::{
    FavoriteNoteMediaKind, FavoriteNotePart, FAVORITE_V4_THRESHOLD, NOTE_FILE_SIZE_LIMIT,
};

/// Maximum bytes of message XML inspected when reading a file attachment message.
const MAX_APP_XML: usize = 256 * 1024;
/// Longest edge in pixels for generated picture thumbnails in notes.
const IMAGE_THUMB_MAX_EDGE: u32 = 240;
/// Maximum JPEG byte length for generated picture thumbnails in notes.
const IMAGE_THUMB_MAX_BYTES: usize = 65_520;

/// Lowercased file extension without a leading dot, or empty when none exists.
fn extension_from_name(name: &str) -> String {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return String::new();
    };
    if stem.is_empty()
        || ext.is_empty()
        || ext.len() > 16
        || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return String::new();
    }
    ext.to_ascii_lowercase()
}

fn image_format_ext(format: image::ImageFormat) -> Option<&'static str> {
    match format {
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Bmp => Some("bmp"),
        _ => None,
    }
}

fn container_ext(container: &str) -> &'static str {
    match container {
        "video/quicktime" => "mov",
        "video/3gpp" => "3gp",
        _ => "mp4",
    }
}

/// Guess an image's format by reading only its leading magic bytes from `file`.
fn guess_image_file_format(file: &PlainFile) -> Option<image::ImageFormat> {
    let reader = BufReader::new(file.open().ok()?);
    image::ImageReader::new(reader)
        .with_guessed_format()
        .ok()?
        .format()
}

/// EXIF orientation of an image file, or upright when it records none.
fn source_orientation_file(file: &PlainFile) -> image::metadata::Orientation {
    use image::ImageDecoder;
    let Ok(raw) = file.open() else {
        return image::metadata::Orientation::NoTransforms;
    };
    let Ok(mut reader) = image::ImageReader::new(BufReader::new(raw)).with_guessed_format() else {
        return image::metadata::Orientation::NoTransforms;
    };
    let limits = crate::media::images::send_image_limits(reader.format(), true);
    reader.limits(limits);
    reader
        .into_decoder()
        .ok()
        .and_then(|mut decoder| decoder.orientation().ok())
        .unwrap_or(image::metadata::Orientation::NoTransforms)
}

/// Decode a JPEG above 16M pixels directly from `file` with IDCT scaling so
/// thumbnail generation stays within the 128 MiB allocation bound.
fn decode_large_jpeg_file(file: &PlainFile) -> Result<image::DynamicImage> {
    use jpeg_decoder::PixelFormat;

    let failure = |_| anyhow::anyhow!(codes::IMAGE_DECODE_FAILED);
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file.open()?));
    decoder.set_max_decoding_buffer_size(crate::media::images::MAX_SEND_IMAGE_ALLOC as usize);
    decoder.read_info().map_err(failure)?;
    let info = decoder.info().context(codes::IMAGE_DECODE_FAILED)?;
    ensure!(
        matches!(info.pixel_format, PixelFormat::L8 | PixelFormat::RGB24),
        codes::UNSUPPORTED_MEDIA
    );
    let (width, height) = decoder.scale(1280, 1280).map_err(failure)?;
    let (width, height) = (u32::from(width), u32::from(height));
    ensure!(
        u64::from(width) * u64::from(height) <= 16_777_216,
        codes::IMAGE_DECODE_LIMIT
    );
    let pixels = decoder.decode().map_err(failure)?;
    match info.pixel_format {
        PixelFormat::L8 => {
            image::GrayImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageLuma8)
        }
        PixelFormat::RGB24 => {
            image::RgbImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageRgb8)
        }
        _ => unreachable!(),
    }
    .context(codes::IMAGE_DECODE_FAILED)
}

/// Decode an image file (up to 200 MiB) from disk without buffering the raw
/// file in memory, keeping the same dimension and pixel-buffer limits as
/// `media_image.rs`'s `decode_send_image`.
fn decode_image_file(file: &PlainFile) -> Result<image::DynamicImage> {
    let format =
        guess_image_file_format(file).ok_or_else(|| anyhow::anyhow!(codes::UNSUPPORTED_MEDIA))?;
    let mut dim_reader = image::ImageReader::with_format(BufReader::new(file.open()?), format);
    dim_reader.limits(crate::media::images::send_image_limits(Some(format), true));
    let (width, height) = dim_reader
        .into_dimensions()
        .map_err(crate::media::images::image_decode_error)?;
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        width > 0
            && height > 0
            && width <= crate::media::images::MAX_SEND_IMAGE_EDGE
            && height <= crate::media::images::MAX_SEND_IMAGE_EDGE,
        codes::IMAGE_DECODE_LIMIT
    );
    if format == image::ImageFormat::Jpeg && pixels > 16_777_216 {
        ensure!(pixels <= 64_000_000, codes::IMAGE_DECODE_LIMIT);
        return decode_large_jpeg_file(file);
    }
    ensure!(pixels <= 16_777_216, codes::IMAGE_DECODE_LIMIT);
    let mut reader = image::ImageReader::with_format(BufReader::new(file.open()?), format);
    reader.limits(crate::media::images::send_image_limits(Some(format), false));
    reader
        .decode()
        .map_err(crate::media::images::image_decode_error)
}

/// Build an upright JPEG thumbnail (at most 240 px on the longest side and
/// 65,520 bytes) from a picture file without buffering or re-encoding the
/// original.
fn image_thumbnail_file(file: &PlainFile) -> Result<Vec<u8>> {
    let mut decoded = decode_image_file(file)?;
    decoded.apply_orientation(source_orientation_file(file));
    crate::media::fit_jpeg(
        &decoded,
        IMAGE_THUMB_MAX_EDGE,
        IMAGE_THUMB_MAX_BYTES,
        crate::media::ImageVariantSizing::DownscaleOnly,
    )
}

/// Metadata extracted from a chat message before downloading its attachment.
struct ChatNoteMediaInfo {
    kind: FavoriteNoteMediaKind,
    duration: u32,
    title: Option<String>,
    format: Option<String>,
}

/// Parse an application file message (`<appmsg><type>6</type>`), returning its
/// title and lowercased file extension (without dot) when present.
fn shared_file_info(content: &str) -> Option<(Option<String>, Option<String>)> {
    if content.len() > MAX_APP_XML {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        content,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let app = if root.has_tag_name("appmsg") {
        root
    } else if root.has_tag_name("msg") {
        crate::quotes::child(root, "appmsg")?
    } else {
        return None;
    };
    let field = |node, name: &str| {
        crate::quotes::child(node, name)
            .and_then(crate::quotes::leaf)
            .filter(|value| !value.is_empty())
    };
    let app_type = field(app, "type")?.trim().parse::<i32>().ok()?;
    if app_type != crate::app_subtypes::FILE {
        return None;
    }
    let title = field(app, "title");
    let ext = crate::quotes::child(app, "appattach")
        .and_then(|attach| field(attach, "fileext"))
        .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|ext| !ext.is_empty() && ext.len() <= 16);
    Some((title, ext))
}

fn usable_name(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 255 && !n.contains('\0'))
        .map(str::to_owned)
}

/// Replace a trailing `.wxgf` suffix (case-insensitive) with `.{ext}`.
fn replace_wxgf_suffix(name: &str, ext: &str) -> String {
    if let Some((stem, suffix)) = name.rsplit_once('.') {
        if !stem.is_empty() && suffix.eq_ignore_ascii_case("wxgf") {
            return format!("{stem}.{ext}");
        }
    }
    name.to_owned()
}

/// Detected format extension (`jpg` or `png`) for a decoded WXGF preview image.
fn converted_wxgf_format(bytes: &[u8]) -> &'static str {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "png",
        _ => "jpg",
    }
}

impl Core {
    /// Resolve every block in `blocks` outside the account lock: decrypt staged
    /// uploads, download/read chat message media, check size limits, and
    /// generate picture/video thumbnails and video duration where needed.
    pub(in crate::runtime::favorites) async fn prepare_note_blocks(
        self: &Arc<Self>,
        account: &str,
        blocks: &[FavoriteNoteBlock],
    ) -> Result<Vec<PreparedNoteBlock>> {
        let mut prepared = Vec::with_capacity(blocks.len());
        for block in blocks {
            match block {
                FavoriteNoteBlock::Bold { text } => {
                    prepared.push(PreparedNoteBlock::Layout(FavoriteNotePart::Bold {
                        text: text.clone(),
                    }))
                }
                FavoriteNoteBlock::Highlight { text } => {
                    prepared.push(PreparedNoteBlock::Layout(FavoriteNotePart::Highlight {
                        text: text.clone(),
                    }))
                }
                FavoriteNoteBlock::List { text, ordered } => {
                    prepared.push(PreparedNoteBlock::Layout(FavoriteNotePart::List {
                        text: text.clone(),
                        ordered: *ordered,
                    }))
                }
                FavoriteNoteBlock::Todo { text, checked } => {
                    prepared.push(PreparedNoteBlock::Layout(FavoriteNotePart::Todo {
                        text: text.clone(),
                        checked: *checked,
                    }))
                }
                FavoriteNoteBlock::Divider => {
                    prepared.push(PreparedNoteBlock::Layout(FavoriteNotePart::Divider))
                }
                FavoriteNoteBlock::Location {
                    latitude_e6,
                    longitude_e6,
                    label,
                } => prepared.push(PreparedNoteBlock::Location {
                    latitude_e6: *latitude_e6,
                    longitude_e6: *longitude_e6,
                    label: label.clone(),
                }),
                FavoriteNoteBlock::Recording {
                    source_id,
                    duration_ms,
                } => {
                    let mut media = self
                        .prepare_staged_note_media(
                            account,
                            source_id,
                            FavoriteNoteMediaKind::Recording,
                        )
                        .await?;
                    media.duration = *duration_ms;
                    prepared.push(PreparedNoteBlock::NewMedia(Box::new(media)));
                }
                FavoriteNoteBlock::Text { text } => {
                    prepared.push(PreparedNoteBlock::Text(text.clone()));
                }
                FavoriteNoteBlock::Image { source_id } => {
                    let media = self
                        .prepare_staged_note_media(account, source_id, FavoriteNoteMediaKind::Image)
                        .await?;
                    prepared.push(PreparedNoteBlock::NewMedia(Box::new(media)));
                }
                FavoriteNoteBlock::Video { source_id } => {
                    let media = self
                        .prepare_staged_note_media(account, source_id, FavoriteNoteMediaKind::Video)
                        .await?;
                    prepared.push(PreparedNoteBlock::NewMedia(Box::new(media)));
                }
                FavoriteNoteBlock::File { source_id } => {
                    let media = self
                        .prepare_staged_note_media(account, source_id, FavoriteNoteMediaKind::File)
                        .await?;
                    prepared.push(PreparedNoteBlock::NewMedia(Box::new(media)));
                }
                FavoriteNoteBlock::Message { message_id } => {
                    let mut media = self.prepare_chat_note_media(account, message_id).await?;
                    media.source_message = Some(message_id.clone());
                    prepared.push(PreparedNoteBlock::NewMedia(Box::new(media)));
                }
                FavoriteNoteBlock::Existing { data_id } => {
                    prepared.push(PreparedNoteBlock::Existing(data_id.clone()));
                }
            }
        }
        Ok(prepared)
    }

    async fn prepare_staged_note_media(
        self: &Arc<Self>,
        account: &str,
        source_id: &str,
        kind: FavoriteNoteMediaKind,
    ) -> Result<PreparedNoteMedia> {
        let core = self.clone();
        let account = account.to_owned();
        let source_id = source_id.to_owned();
        blocking(move || core.prepare_staged_note_media_blocking(&account, &source_id, kind)).await
    }

    fn prepare_staged_note_media_blocking(
        &self,
        account: &str,
        source_id: &str,
        kind: FavoriteNoteMediaKind,
    ) -> Result<PreparedNoteMedia> {
        let meta = self.store.media_source_metadata(account, source_id)?;
        check_note_file_size(meta.byte_length, codes::INVALID_FAVORITE_NOTE)?;
        let (meta, file) = self.source_file(account, source_id)?;
        check_note_file_size(file.byte_length, codes::INVALID_FAVORITE_NOTE)?;
        let name_ext = extension_from_name(&meta.name);
        match kind {
            FavoriteNoteMediaKind::Image => {
                let detected = guess_image_file_format(&file)
                    .and_then(image_format_ext)
                    .context(codes::INVALID_FAVORITE_NOTE)?;
                let thumb = image_thumbnail_file(&file)
                    .map_err(|_| anyhow::anyhow!(codes::INVALID_FAVORITE_NOTE))?;
                let digest = file.favorite_digest()?;
                let format = if name_ext.is_empty() {
                    detected.to_owned()
                } else {
                    name_ext
                };
                let title =
                    usable_name(Some(&meta.name)).unwrap_or_else(|| format!("image.{format}"));
                Ok(PreparedNoteMedia {
                    kind,
                    format,
                    title,
                    duration: 0,
                    data: Arc::new(file),
                    digest,
                    thumb: Some(thumb),
                    source_message: None,
                })
            }
            FavoriteNoteMediaKind::Video => {
                let container = file
                    .video_container()
                    .map_err(|_| anyhow::anyhow!(codes::INVALID_FAVORITE_NOTE))?;
                let duration = match crate::media::video_duration_file(&file, || Ok(())) {
                    Ok(seconds) => seconds,
                    Err(error)
                        if codes::MEDIA_ENCODER_UNAVAILABLE.is_in(&error)
                            || codes::MEDIA_ENCODER_TIMEOUT.is_in(&error) =>
                    {
                        return Err(error);
                    }
                    Err(_) => bail!(codes::INVALID_FAVORITE_NOTE),
                };
                let thumb = match crate::media::video_thumbnail_file(&file, || Ok(())) {
                    Ok(jpeg) => jpeg,
                    Err(error)
                        if codes::MEDIA_ENCODER_UNAVAILABLE.is_in(&error)
                            || codes::MEDIA_ENCODER_TIMEOUT.is_in(&error) =>
                    {
                        return Err(error);
                    }
                    Err(_) => bail!(codes::INVALID_FAVORITE_NOTE),
                };
                let digest = file.favorite_digest()?;
                let format = if name_ext.is_empty() {
                    container_ext(container).to_owned()
                } else {
                    name_ext
                };
                let title =
                    usable_name(Some(&meta.name)).unwrap_or_else(|| format!("video.{format}"));
                Ok(PreparedNoteMedia {
                    kind,
                    format,
                    title,
                    duration,
                    data: Arc::new(file),
                    digest,
                    thumb: Some(thumb),
                    source_message: None,
                })
            }
            FavoriteNoteMediaKind::File | FavoriteNoteMediaKind::Recording => {
                if kind == FavoriteNoteMediaKind::Recording {
                    use crate::media::voice::{detect_voice_format, VoiceFormatKind};
                    ensure!(name_ext == "speex", codes::INVALID_FAVORITE_NOTE);
                    // Raw WeChat Speex has no identifying container. Reject recognizable
                    // conflicting formats without claiming to decode the recording.
                    let mut header = Vec::new();
                    file.open()?.take(64).read_to_end(&mut header)?;
                    ensure!(
                        detect_voice_format(&header, None) == VoiceFormatKind::Unknown
                            && !header.starts_with(b"OggS")
                            && image::guess_format(&header).is_err(),
                        codes::INVALID_FAVORITE_NOTE
                    );
                }
                let digest = file.favorite_digest()?;
                let title = usable_name(Some(&meta.name)).unwrap_or_else(|| "file".into());
                Ok(PreparedNoteMedia {
                    kind,
                    format: name_ext,
                    title,
                    duration: 0,
                    data: Arc::new(file),
                    digest,
                    thumb: None,
                    source_message: None,
                })
            }
            _ => bail!(codes::INVALID_FAVORITE_NOTE),
        }
    }

    async fn prepare_chat_note_media(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<PreparedNoteMedia> {
        let info = self.inspect_chat_note_message(account, message_id).await?;
        self.check_chat_favorite_asset_sizes(account, message_id)
            .await?;
        let cancel = AtomicBool::new(false);
        let data_asset = self
            .resolve_source_media_asset(account, message_id, &cancel, Some(NOTE_FILE_SIZE_LIMIT))
            .await
            .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
        let thumb_asset = match info.kind {
            FavoriteNoteMediaKind::Image | FavoriteNoteMediaKind::Video => self
                .resolve_source_thumbnail(
                    account,
                    message_id,
                    &cancel,
                    FAVORITE_V4_THRESHOLD as u64,
                )
                .await
                .ok()
                .flatten(),
            _ => None,
        };
        let core = self.clone();
        let account = account.to_owned();
        blocking(move || {
            core.read_chat_note_media_blocking(&account, info, data_asset, thumb_asset)
        })
        .await
    }

    async fn inspect_chat_note_message(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<ChatNoteMediaInfo> {
        let owned = account.to_owned();
        let id_str = message_id.to_owned();
        self.read(account, move |core| {
            let own = core.account_state(&owned)?.own_username.clone();
            let id = crate::source_message_id(&id_str).context(codes::MESSAGE_NOT_FOUND)?;
            let msg = match core.profile_reader_owned(&owned)?.message(&id, Some(&own)) {
                Ok(msg) => msg,
                Err(
                    wechat_profile::ProfileError::NotCached
                    | wechat_profile::ProfileError::InvalidQuery,
                ) => bail!(codes::MESSAGE_NOT_FOUND),
                Err(error) => return Err(error.into()),
            };
            let peer = msg
                .peer
                .clone()
                .filter(|peer| !peer.is_empty())
                .context(codes::MESSAGE_NOT_FOUND)?;
            ensure!(
                msg.message_type != MSG_TYPE_RECALLED_SYS,
                codes::MESSAGE_RECALLED
            );
            if let Some(server) = msg.server_message_id.as_deref() {
                ensure!(
                    core.store.recall_marker(&owned, &peer, server)?.is_none(),
                    codes::MESSAGE_RECALLED
                );
            }
            let raw = msg.content.text.as_deref().unwrap_or_default();
            let content = crate::message_summary::strip_group_sender_prefix(
                Some(&peer),
                msg.sender.as_deref(),
                raw,
            );
            match msg.message_type {
                MSG_TYPE_IMAGE => Ok(ChatNoteMediaInfo {
                    kind: FavoriteNoteMediaKind::Image,
                    duration: 0,
                    title: None,
                    format: None,
                }),
                MSG_TYPE_VIDEO => Ok(ChatNoteMediaInfo {
                    kind: FavoriteNoteMediaKind::Video,
                    duration: super::super::add::video_seconds(content),
                    title: None,
                    format: None,
                }),
                MSG_TYPE_APP => {
                    let (title, format) = shared_file_info(content)
                        .ok_or_else(|| anyhow::anyhow!(codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE))?;
                    Ok(ChatNoteMediaInfo {
                        kind: FavoriteNoteMediaKind::File,
                        duration: 0,
                        title,
                        format,
                    })
                }
                _ => bail!(codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE),
            }
        })
        .await
    }

    /// Refuse a chat message whose known non-thumbnail copies are all over
    /// `NOTE_FILE_SIZE_LIMIT` (200 MiB) with `FAVORITE_MEDIA_TOO_LARGE` before
    /// attempting any download or read.
    pub(in crate::runtime::favorites) async fn check_chat_favorite_asset_sizes(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<()> {
        let core = self.clone();
        let account = account.to_owned();
        let message_id = message_id.to_owned();
        let assets = blocking(move || core.media_assets(&account, &message_id)).await?;
        let candidates: Vec<_> = assets
            .into_iter()
            .filter(|a| {
                a.variant != MediaVariant::Thumbnail
                    && !crate::downloads::candidates::is_terminal_unavailable_state(&a.state)
            })
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let any_fits = candidates.iter().any(|a| {
            a.byte_length
                .or(a.advertised_byte_length)
                .is_none_or(|n| n <= NOTE_FILE_SIZE_LIMIT)
        });
        if !any_fits {
            if let Some(smallest) = candidates
                .iter()
                .filter_map(|a| a.byte_length.or(a.advertised_byte_length))
                .min()
            {
                check_note_file_size(smallest, codes::FAVORITE_MEDIA_UNAVAILABLE)?;
            }
        }
        Ok(())
    }

    fn read_chat_thumbnail(&self, account: &str, asset: Option<MediaAsset>) -> Option<Vec<u8>> {
        let asset = asset?;
        let stream = self
            .media_content_stream(account, &asset.id, |_, _| None)
            .ok()?;
        let thumb_content_type = stream.content_type;
        let mut bytes = Vec::new();
        stream
            .body
            .take(FAVORITE_V4_THRESHOLD as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.is_empty() || bytes.len() > FAVORITE_V4_THRESHOLD {
            return None;
        }
        if thumb_content_type == "image/x-wxgf" {
            bytes = wechat_media::wxgf_preview(&bytes).ok()?.bytes;
        }
        (!bytes.is_empty() && bytes.len() <= FAVORITE_V4_THRESHOLD).then_some(bytes)
    }

    fn read_chat_note_media_blocking(
        &self,
        account: &str,
        info: ChatNoteMediaInfo,
        data_asset: MediaAsset,
        thumb_asset: Option<MediaAsset>,
    ) -> Result<PreparedNoteMedia> {
        let (content_type, file) =
            self.favorite_asset_file(account, &data_asset.id, NOTE_FILE_SIZE_LIMIT)?;
        match info.kind {
            FavoriteNoteMediaKind::Image => {
                let converted_wxgf = content_type == "image/x-wxgf";
                let (file, format) = if converted_wxgf {
                    let raw = file
                        .read_bounded(FAVORITE_V4_THRESHOLD)
                        .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?;
                    let converted = wechat_media::wxgf_preview(&raw)
                        .context(codes::FAVORITE_MEDIA_UNAVAILABLE)?
                        .bytes;
                    check_note_file_size(
                        converted.len() as u64,
                        codes::FAVORITE_MEDIA_UNAVAILABLE,
                    )?;
                    let format = converted_wxgf_format(&converted).to_owned();
                    let converted_file =
                        PlainFile::write_with("wechat-favorite-wxgf-", |output| {
                            output.write_all(&converted)?;
                            Ok(())
                        })?;
                    (converted_file, format)
                } else {
                    let asset_ext = data_asset
                        .filename
                        .as_deref()
                        .map(extension_from_name)
                        .unwrap_or_default();
                    let format = if asset_ext.is_empty() {
                        guess_image_file_format(&file)
                            .and_then(image_format_ext)
                            .unwrap_or("jpg")
                            .to_owned()
                    } else {
                        asset_ext
                    };
                    (file, format)
                };
                let thumb = self
                    .read_chat_thumbnail(account, thumb_asset)
                    .or_else(|| image_thumbnail_file(&file).ok());
                let digest = file.favorite_digest()?;
                let title = usable_name(data_asset.filename.as_deref())
                    .map(|name| {
                        if converted_wxgf {
                            replace_wxgf_suffix(&name, &format)
                        } else {
                            name
                        }
                    })
                    .unwrap_or_else(|| format!("image.{format}"));
                Ok(PreparedNoteMedia {
                    kind: info.kind,
                    format,
                    title,
                    duration: 0,
                    data: Arc::new(file),
                    digest,
                    thumb,
                    source_message: None,
                })
            }
            FavoriteNoteMediaKind::Video => {
                let duration = if info.duration != 0 {
                    info.duration
                } else {
                    crate::media::video_duration_file(&file, || Ok(())).unwrap_or(0)
                };
                let thumb = self
                    .read_chat_thumbnail(account, thumb_asset)
                    .or_else(|| crate::media::video_thumbnail_file(&file, || Ok(())).ok());
                let digest = file.favorite_digest()?;
                let asset_ext = data_asset
                    .filename
                    .as_deref()
                    .map(extension_from_name)
                    .unwrap_or_default();
                let format = if asset_ext.is_empty() {
                    "mp4".to_owned()
                } else {
                    asset_ext
                };
                let title = usable_name(data_asset.filename.as_deref())
                    .unwrap_or_else(|| format!("video.{format}"));
                Ok(PreparedNoteMedia {
                    kind: info.kind,
                    format,
                    title,
                    duration,
                    data: Arc::new(file),
                    digest,
                    thumb,
                    source_message: None,
                })
            }
            FavoriteNoteMediaKind::File => {
                let digest = file.favorite_digest()?;
                let title = usable_name(info.title.as_deref())
                    .or_else(|| usable_name(data_asset.filename.as_deref()))
                    .unwrap_or_else(|| "file".into());
                let format = info
                    .format
                    .filter(|ext| !ext.is_empty())
                    .unwrap_or_else(|| extension_from_name(&title));
                Ok(PreparedNoteMedia {
                    kind: info.kind,
                    format,
                    title,
                    duration: 0,
                    data: Arc::new(file),
                    digest,
                    thumb: None,
                    source_message: None,
                })
            }
            _ => bail!(codes::INVALID_FAVORITE_NOTE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wxgf_suffix_and_format_helpers_handle_jpeg_and_png() {
        assert_eq!(replace_wxgf_suffix("photo.wxgf", "jpg"), "photo.jpg");
        assert_eq!(replace_wxgf_suffix("PHOTO.WXGF", "png"), "PHOTO.png");
        assert_eq!(replace_wxgf_suffix("a.b.wxgf", "jpg"), "a.b.jpg");
        assert_eq!(replace_wxgf_suffix("photo.jpg", "png"), "photo.jpg");
        assert_eq!(replace_wxgf_suffix("photo", "jpg"), "photo");

        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(converted_wxgf_format(&png), "png");

        let mut jpg = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut jpg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        assert_eq!(converted_wxgf_format(&jpg), "jpg");
    }

    fn plain_image(bytes: &[u8]) -> PlainFile {
        PlainFile::write_with("wechat-note-img-test-", |output| {
            output.write_all(bytes)?;
            Ok(())
        })
        .unwrap()
    }

    fn encode_image(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    fn encode_luma_image(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_luma8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn tall_jpeg_and_png_note_thumbnails_succeed_within_limits() {
        for (width, height, format) in [
            (1080u32, 12_000u32, image::ImageFormat::Jpeg),
            (1080, 20_000, image::ImageFormat::Jpeg),
            (16, 32_768, image::ImageFormat::Jpeg),
            (1080, 5_000, image::ImageFormat::Png),
            (1080, 12_000, image::ImageFormat::Png),
        ] {
            let file = plain_image(&encode_image(width, height, format));
            let pixels = u64::from(width) * u64::from(height);
            if format == image::ImageFormat::Jpeg && pixels > 16_777_216 {
                let decoded = decode_image_file(&file).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (135, 2500));
            }
            let thumb = image_thumbnail_file(&file).unwrap();
            assert!(thumb.len() <= IMAGE_THUMB_MAX_BYTES);
            let inspected = wechat_protocol::media::inspect_image(&thumb).unwrap();
            assert!(inspected.width >= 1 && inspected.height >= 1);
            assert!(inspected.width <= IMAGE_THUMB_MAX_EDGE);
            assert!(inspected.height <= IMAGE_THUMB_MAX_EDGE);
        }
    }

    #[test]
    fn note_image_decode_still_rejects_above_max_edge_and_pixel_budgets() {
        for (width, height) in [(32_769, 16), (16, 32_769)] {
            for format in [image::ImageFormat::Jpeg, image::ImageFormat::Png] {
                let file = plain_image(&encode_image(width, height, format));
                let error = decode_image_file(&file).unwrap_err();
                assert!(codes::IMAGE_DECODE_LIMIT.is(&error));
            }
        }
        let over_jpeg_pixels =
            plain_image(&encode_luma_image(32_768, 2_000, image::ImageFormat::Jpeg));
        assert!(codes::IMAGE_DECODE_LIMIT.is(&decode_image_file(&over_jpeg_pixels).unwrap_err()));

        let over_png_pixels =
            plain_image(&encode_luma_image(1080, 16_000, image::ImageFormat::Png));
        assert!(codes::IMAGE_DECODE_LIMIT.is(&decode_image_file(&over_png_pixels).unwrap_err()));
    }
}
