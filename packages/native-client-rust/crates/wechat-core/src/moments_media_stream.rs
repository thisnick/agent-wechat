//! Byte-range parsing, streaming types, and disk streaming for Moments media.
use crate::moments::{coded, parse_id};
use crate::Core;
use anyhow::{ensure, Result};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use wechat_error::codes;
use wechat_profile::{MomentMediaVariant, MomentPost};

/// Threshold above which disk-cached regular Moments `.mp4` files stream from
/// disk rather than buffering into RAM.
const DISK_STREAM_THRESHOLD_BYTES: u64 = 4 * 1024 * 1024;
/// Chunk size read when streaming a cached regular Moments video from disk.
const DISK_STREAM_CHUNK_BYTES: usize = 256 * 1024;

/// Conditional and byte-range headers supplied when opening a Moments media stream.
#[derive(Debug, Clone, Default)]
pub struct MomentMediaRangeRequest {
    /// Raw HTTP `Range` header value, if sent by the caller.
    pub range: Option<String>,
    /// Raw HTTP `If-Range` header value, if sent by the caller.
    pub if_range: Option<String>,
    /// Raw HTTP `If-None-Match` header value, if sent by the caller.
    pub if_none_match: Option<String>,
    /// True for `HEAD` requests (no body chunks need to be streamed).
    pub head_only: bool,
}

/// Incrementally streamed body for a Moments video. Dropping `rx` cancels the
/// upstream or disk reader promptly.
pub struct MomentStreamBody {
    /// Canonical media type (for example `video/mp4`).
    pub content_type: String,
    /// Total length of the complete entity in bytes, when known.
    pub byte_length: Option<u64>,
    /// Inclusive `(start, end)` byte range for `206 Partial Content`, or `None` for `200 OK`.
    pub range: Option<(u64, u64)>,
    /// Strong quoted entity tag (for example `"channels-123-700000000"`).
    pub etag: String,
    /// Bounded stream of decoded chunks (`<= 256 KiB` each).
    pub rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
}

/// One Moments media item prepared for an HTTP content response.
pub enum MomentMediaStream {
    /// Fully buffered bytes (photos, thumbnails, simulator media, or small cached files).
    Bytes(wechat_profile::CachedBytes),
    /// Incrementally streamed body (Channels videos or large disk-cached videos).
    Stream(MomentStreamBody),
    /// Client's `If-None-Match` matched the entity tag (`304 Not Modified`).
    NotModified {
        /// Matching quoted entity tag.
        etag: String,
    },
    /// Requested byte range cannot be satisfied for `total_bytes` (`416`).
    RangeNotSatisfiable {
        /// Total length of the complete entity in bytes.
        total_bytes: u64,
        /// Current quoted entity tag.
        etag: String,
    },
}

/// Parse a single HTTP `Range: bytes=...` header against a known `total` byte length.
pub fn parse_byte_range_u64(value: &str, total: u64) -> Option<(u64, u64)> {
    let (start, end) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    if total == 0 || end.contains(',') {
        return None;
    }
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        return (suffix > 0).then(|| (total.saturating_sub(suffix), total - 1));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        total - 1
    } else {
        end.parse::<u64>().ok()?.min(total - 1)
    };
    (start < total && end >= start).then_some((start, end))
}

/// Parse an HTTP `Range: bytes=start-[end]` header when the total length is not yet known.
pub(crate) fn parse_open_byte_range_u64(value: &str) -> Option<(u64, Option<u64>)> {
    let (start, end) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() || end.contains(',') {
        return None;
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        None
    } else {
        let end = end.parse::<u64>().ok()?;
        if end < start {
            return None;
        }
        Some(end)
    };
    Some((start, end))
}

/// True when an HTTP `If-None-Match` header matches `etag` (RFC 9110 weak comparison).
pub fn etag_matches(header: &str, etag: &str) -> bool {
    let target = etag.trim().strip_prefix("W/").unwrap_or(etag.trim());
    header.split(',').any(|candidate| {
        let item = candidate.trim();
        if item == "*" {
            return true;
        }
        let normalized = item.strip_prefix("W/").unwrap_or(item);
        normalized == target
    })
}

impl Core {
    /// Streaming variant of [`Self::moment_media`] supporting HTTP byte ranges
    /// and Channels videos larger than `MAX_CHANNELS_VIDEO_BYTES`.
    pub async fn moment_media_stream(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        thumb: bool,
        range: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        parse_id(id)?;
        // An unknown account keeps the store's own error.
        self.store.account(account)?;
        self.moment_media_stream_uncoded(account, id, index, thumb, range)
            .await
            .map_err(coded)
    }

    async fn moment_media_stream_uncoded(
        self: &Arc<Self>,
        account: &str,
        id: &str,
        index: usize,
        thumb: bool,
        range: MomentMediaRangeRequest,
    ) -> Result<MomentMediaStream> {
        let id = parse_id(id)?;
        ensure!(
            !self.moment_known_deleted(account, id).await?,
            codes::MOMENT_NOT_FOUND
        );
        if let Some(post) = self.stored_moment(account, id).await? {
            if let Some(cached) = self
                .cached_moment_media_stream(account, post, index, thumb, &range)
                .await?
            {
                return Ok(cached);
            }
        }
        let read = self.moment_post(account, id, false).await?;
        ensure!(!read.deleted, codes::MOMENT_NOT_FOUND);
        let post = read.post;
        if index == 0
            && post.media.is_empty()
            && crate::moments_view::is_channels_content_type(post.content_type)
        {
            return self
                .moment_channels_media_stream(account, id, thumb, range)
                .await;
        }
        if let Some(cached) = self
            .cached_moment_media_stream(account, post.clone(), index, thumb, &range)
            .await?
        {
            return Ok(cached);
        }
        if !thumb
            && post.media.get(index).is_some_and(|m| m.is_video())
            && self.upstream.kind() != crate::upstream::UpstreamKind::Simulator
        {
            return self
                .stream_regular_moment_video(account, post, index, range)
                .await;
        }
        let downloaded = self
            .download_regular_moment_media(account, post, index, thumb)
            .await?;
        Ok(MomentMediaStream::Bytes(downloaded))
    }

    /// Cached Moments media for streaming: large cached MP4 videos stream from
    /// disk in bounded chunks; photos, thumbnails, and small files return bytes.
    async fn cached_moment_media_stream(
        self: &Arc<Self>,
        account: &str,
        post: MomentPost,
        index: usize,
        thumb: bool,
        range: &MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        let Some(variant) = post
            .media
            .get(index)
            .map(|media| super::variant_of(media, thumb))
        else {
            return Ok(None);
        };
        if variant == MomentMediaVariant::Video {
            if let Some(stream) = self
                .stream_cached_moment_video(account, &post, index, range)
                .await?
            {
                return Ok(Some(stream));
            }
        }
        Ok(self
            .cached_moment_media(account, post, index, thumb)
            .await?
            .map(MomentMediaStream::Bytes))
    }

    async fn stream_cached_moment_video(
        self: &Arc<Self>,
        account: &str,
        post: &MomentPost,
        index: usize,
        range: &MomentMediaRangeRequest,
    ) -> Result<Option<MomentMediaStream>> {
        let Ok(relative) =
            wechat_profile::moment_media_path(post, index, MomentMediaVariant::Video)
        else {
            return Ok(None);
        };
        let a = account.to_owned();
        let rel = relative.clone();
        let located = self
            .read(account, move |core| {
                let (location, _) = core.profile_location_keys(&a)?;
                Ok(open_cached_moment_video_file(
                    location.root(),
                    std::path::Path::new(&rel),
                ))
            })
            .await?;
        let Some((file, total, mtime_nanos)) = located else {
            return Ok(None);
        };
        let etag = format!("\"sns-video-{}-{}-{total}-{mtime_nanos}\"", post.id, index);
        if range
            .if_none_match
            .as_deref()
            .is_some_and(|header| etag_matches(header, &etag))
        {
            return Ok(Some(MomentMediaStream::NotModified { etag }));
        }
        let use_range = range.range.is_some()
            && range
                .if_range
                .as_deref()
                .is_none_or(|value| value.trim() == etag);
        let selected = if use_range {
            let Some(bounds) =
                parse_byte_range_u64(range.range.as_deref().unwrap_or_default(), total)
            else {
                return Ok(Some(MomentMediaStream::RangeNotSatisfiable {
                    total_bytes: total,
                    etag,
                }));
            };
            Some(bounds)
        } else {
            None
        };
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        if !range.head_only {
            let (start, len_to_read) = match selected {
                Some((start, end)) => (start, end - start + 1),
                None => (0, total),
            };
            spawn_disk_range_reader(tokio::fs::File::from_std(file), start, len_to_read, tx);
        }
        Ok(Some(MomentMediaStream::Stream(MomentStreamBody {
            content_type: "video/mp4".to_owned(),
            byte_length: Some(total),
            range: selected,
            etag,
            rx,
        })))
    }
}

/// Open a cached Moments video file safely under `root`: rejects any symlink along
/// intermediate or leaf path components, opens once with `O_NOFOLLOW | O_CLOEXEC`,
/// and checks size/type against the opened descriptor to avoid TOCTOU re-opens.
fn open_cached_moment_video_file(
    root: &std::path::Path,
    relative: &std::path::Path,
) -> Option<(std::fs::File, u64, u128)> {
    let mut here = root.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    if components.is_empty() {
        return None;
    }
    for (idx, component) in components.iter().enumerate() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        here.push(part);
        let meta = std::fs::symlink_metadata(&here).ok()?;
        let is_leaf = idx + 1 == components.len();
        if wechat_platform::is_link(&meta)
            || if is_leaf {
                !meta.is_file()
            } else {
                !meta.is_dir()
            }
        {
            return None;
        }
    }
    let mut options = wechat_platform::OpenOptions::new();
    options.read(true).custom_flags(wechat_platform::NOFOLLOW);
    let file = options.open(&here).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let len = meta.len();
    if len <= DISK_STREAM_THRESHOLD_BYTES || len > wechat_profile::MAX_MOMENT_VIDEO_BYTES as u64 {
        return None;
    }
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0u128, |d| d.as_nanos());
    Some((file, len, mtime_nanos))
}

fn spawn_disk_range_reader(
    mut file: tokio::fs::File,
    start: u64,
    len_to_read: u64,
    tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
) {
    tokio::spawn(async move {
        if start > 0 {
            if let Err(error) = file.seek(std::io::SeekFrom::Start(start)).await {
                let _ = tx.send(Err(error)).await;
                return;
            }
        }
        let mut remaining = len_to_read;
        while remaining > 0 {
            let want = remaining.min(DISK_STREAM_CHUNK_BYTES as u64) as usize;
            let mut buf = vec![0u8; want];
            match file.read(&mut buf).await {
                Ok(0) => {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "cached video truncated",
                        )))
                        .await;
                    break;
                }
                Ok(read) => {
                    buf.truncate(read);
                    remaining -= read as u64;
                    if tx.send(Ok(buf)).await.is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = tx.send(Err(error)).await;
                    break;
                }
            }
        }
    });
}
